require 'natalie/inline'
require 'linenoise/linenoise.c'
require 'linenoise.rs'

module Linenoise
  class << self
    def completion_callback=(callback)
      raise TypeError, "wrong argument type #{callback.class} (expected Proc)" unless callback.is_a?(Proc)

      @completion_callback = callback
    end

    def hints_callback=(callback)
      raise TypeError, "wrong argument type #{callback.class} (expected Proc)" unless callback.is_a?(Proc)

      @hints_callback = callback
    end

    def highlight_callback=(callback)
      raise TypeError, "wrong argument type #{callback.class} (expected Proc)" unless callback.is_a?(Proc)

      @highlight_callback = callback
    end

    def readline(prompt)
      __rust_call__('nat_rust_linenoise_readline', prompt, @completion_callback, @hints_callback, @highlight_callback)
    end

    def add_history(line) = __rust_call__('nat_rust_linenoise_add_history', line)
    def history = __rust_call__('nat_rust_linenoise_history')
    def history=(lines)
      __rust_call__('nat_rust_linenoise_set_history', lines)
    end
    def history_max_len=(length)
      __rust_call__('nat_rust_linenoise_set_history_max_len', length)
    end
    def load_history(path) = __rust_call__('nat_rust_linenoise_load_history', path)
    def save_history(path) = __rust_call__('nat_rust_linenoise_save_history', path)
    def clear_screen = __rust_call__('nat_rust_linenoise_clear_screen')
    def multi_line = __rust_call__('nat_rust_linenoise_multi_line')
    def multi_line=(enabled)
      __rust_call__('nat_rust_linenoise_set_multi_line', enabled)
    end
  end
end
