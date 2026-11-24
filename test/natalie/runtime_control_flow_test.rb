require_relative '../spec_helper'

describe 'Runtime control flow' do
  it 'checked blocks consume redo and next when called from rust' do
    -> do
      visits = []
      result =
        [1, 2].map do |value|
          begin
            redo if visits.empty?
            next :next_value if value == 1
            value
          ensure
            visits << value
          end
        end
      p [result, visits]

      def call_rust
        :receiver.tap { return :returned }
        :unreachable
      end
      p call_rust
    end.should output("[[:next_value, 2], [1, 1, 2]]\n:returned\n", '')
  end

  it 'throw runs nested ensures and preserves the pending value and exception state' do
    -> do
      events = []
      result =
        catch(:done) do
          begin
            raise 'outer'
          rescue StandardError
            begin
              begin
                throw :done, String.new('payload')
              rescue Exception
                events << :rescued
              ensure
                GC.start
                events << [:inner, $!.message]
              end
            ensure
              events << [:outer, $!.message]
            end
          end
        end
      p [result, events]
      p $!
    end.should output("[\"payload\", [[:inner, \"outer\"], [:outer, \"outer\"]]]\nnil\n", '')
  end

  it 'throw from ensure replaces the pending throw' do
    -> do
      p catch(:done) {
          begin
            throw :done, :original
          ensure
            throw :done, :replacement
          end
        }
    end.should output(":replacement\n", '')
  end
end
