require 'natalie/inline'

class IO
  def nonblock? = __rust_call__('nat_rust_io_nonblock_p')

  def nonblock=(value)
    __rust_call__('nat_rust_io_set_nonblock', value)
  end
end
