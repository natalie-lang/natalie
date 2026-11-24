require 'rbconfig'
require_relative 'runtime_test_helper'
require_relative 'llvm/object_linker'
require_relative '../../lib/natalie/compiler/backends/llvm_backend'

module CompilerTestHelper
  include RuntimeTestHelper
  include LlvmObjectLinker
end
