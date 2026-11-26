require 'natalie/inline'
require 'yaml_support.c'
require 'yaml.rs'

__ld_flags__ '-lyaml'

module YAML
  # Builds the events lib/yaml.rs emits. Scalar styles: 0 any, 1 plain,
  # 2 single-quoted. Collection styles: 0 any, 1 block.
  def self.dump(value, io = nil)
    events = []
    emit_value = nil
    scalar = ->(tag, text, plain_implicit, quoted_implicit, style) do
      events << [0, tag, text, plain_implicit, quoted_implicit, style]
    end
    mapping = ->(tag, implicit, style, pairs) do
      events << [3, tag, implicit, style]
      pairs.each do |key, item|
        emit_value.(key)
        emit_value.(item)
      end
      events << [4]
    end
    emit_value =
      lambda do |item|
        case item
        when Array
          events << [1, 'tag:yaml.org,2002:seq', 1, 0]
          item.each { |element| emit_value.(element) }
          events << [2]
        when Class
          scalar.('!ruby/class', item.inspect, 0, 0, 2)
        when Exception
          mapping.(
            "!ruby/exception:#{item.class.inspect}",
            0,
            0,
            [['message', item.message], ['backtrace', item.backtrace]],
          )
        when false
          scalar.('tag:yaml.org,2002:null', 'false', 1, 0, 1)
        when Float
          text =
            if item.nan?
              '.nan'
            elsif item.infinite?
              item.positive? ? '.inf' : '-.inf'
            else
              item.to_s
            end
          scalar.('tag:yaml.org,2002:float', text, 1, 0, 1)
        when Hash
          mapping.('tag:yaml.org,2002:map', 1, 0, item)
        when Integer
          scalar.('tag:yaml.org,2002:int', item.to_s, 1, 0, 1)
        when Module
          scalar.('!ruby/module', item.inspect, 0, 0, 2)
        when nil
          scalar.('tag:yaml.org,2002:null', '', 1, 0, 1)
        when Range
          mapping.('!ruby/range', 0, 1, [['begin', item.begin], ['end', item.end], ['excl', item.exclude_end?]])
        when Regexp
          scalar.('!ruby/regexp', item.inspect, 0, 0, 1)
        when String
          scalar.('tag:yaml.org,2002:str', item, 1, 1, Float(item, exception: false) ? 2 : 1)
        when Symbol
          scalar.('tag:yaml.org,2002:str', ":#{item}", 1, 0, 1)
        when Time
          scalar.('tag:yaml.org,2002:timestamp', item.to_s, 0, 0, 1)
        when true
          scalar.('tag:yaml.org,2002:null', 'true', 1, 0, 1)
        else
          if defined?(::Date) && item.is_a?(::Date)
            emit_value.(item.to_s)
          elsif defined?(::OpenStruct) && item.is_a?(::OpenStruct)
            mapping.('!ruby/object:OpenStruct', 0, 1, item.to_h.map { |key, field| [key.to_s, field] })
          elsif item.is_a?(Struct)
            tag = item.class.name ? "!ruby/struct:#{item.class.name}" : '!ruby/struct'
            mapping.(tag, 0, 1, item.to_h.map { |key, field| [key.to_s, field] })
          else
            pairs =
              item.instance_variables.map { |name| [name.to_s.delete_prefix('@'), item.instance_variable_get(name)] }
            mapping.("!ruby/object:#{item.class.inspect}", 0, 0, pairs)
          end
        end
      end
    emit_value.(value)

    output, problem = __rust_call__('nat_rust_yaml_emit', events)
    raise "Error in yaml_emitter_emit: #{problem}" if problem
    return output unless io

    io.write(output)
    io
  end

  # Token types are libyaml's yaml_token_type_t values.
  def self.load(input)
    input = input.to_io.read if input.is_a?(IO) || input.respond_to?(:to_io)
    tokens = __rust_call__('nat_rust_yaml_tokens', input)
    index = 0
    next_token = -> do
      token = tokens.fetch(index)
      index += 1
      token
    end
    load_value =
      lambda do |token|
        type, text, style = token
        case type
        when 0
          raise ArgumentError, 'Invalid YAML input'
        when 21
          next text if [2, 3].include?(style)
          next text[1..].to_sym if text.start_with?(':')

          Integer(text, 10, exception: false) || Float(text, exception: false) || text
        when 7, 10
          array = []
          loop do
            token = next_token.()
            break if [9, 11].include?(token[0])

            array << load_value.(token) unless [14, 15].include?(token[0])
          end
          array
        when 8, 12
          hash = {}
          loop do
            token = next_token.()
            break if [9, 11].include?(token[0])
            raise ArgumentError, 'Expected key token' unless token[0] == 16

            key = load_value.(next_token.())
            raise ArgumentError, 'Expected value token' unless next_token.()[0] == 17

            hash[key] = load_value.(next_token.())
          end
          hash
        end
      end

    loaded = false
    result = nil
    loop do
      token = next_token.()
      break if token[0] == 2

      result = load_value.(token)
      loaded = true
    end
    raise NotImplementedError, 'TODO: Implement YAML.load' unless loaded

    result
  end

  class << self
    alias unsafe_load load
  end

  def self.load_file(file)
    File.open(file) { |fh| self.load(fh) }
  end
end

# Compatibility version, required to run the specs
module Psych
  VERSION = '4.0.0'.freeze
end

class Object
  def to_yaml
    YAML.dump(self)
  end
end
