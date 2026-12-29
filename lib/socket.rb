require 'socket_support.c'
require 'socket.rs'

class SocketError < StandardError
end

class BasicSocket < IO
  def initialize(...)
    super
    binmode
    self.sync = true
  end

  def close_read
    raise IOError, 'closed stream' if closed?
    return if @read_closed

    if @write_closed
      close
    else
      begin
        rust_call!('nat_rust_socket_shutdown', fileno, Socket::SHUT_RD)
      rescue SystemCallError
        nil
      end
    end
    @read_closed = true
    nil
  end

  def close_write
    raise IOError, 'closed stream' if closed?
    return if @write_closed

    if @read_closed
      close
    else
      begin
        rust_call!('nat_rust_socket_shutdown', fileno, Socket::SHUT_WR)
      rescue SystemCallError
        nil
      end
    end
    @write_closed = true
    nil
  end

  def getpeername = rust_call!('nat_rust_socket_address', fileno, true)
  def getsockname = rust_call!('nat_rust_socket_address', fileno, false)

  def getsockopt(level, optname)
    level = Socket.const_name_to_i(level)
    optname = level == Socket::IPPROTO_UDP ? :UDP_CORK : :TCP_CORK if optname.to_s == 'CORK'
    optname = Socket.const_name_to_i(optname)
    family = rust_call!('nat_rust_socket_family', getsockname)
    data = rust_call!('nat_rust_socket_getsockopt', fileno, level, optname)
    Socket::Option.new(family, level, optname, data)
  end

  def local_address
    packed = getsockname
    socktype = rust_call!('nat_rust_socket_getsockopt', fileno, Socket::SOL_SOCKET, Socket::SO_TYPE).unpack1('i')
    Addrinfo.new(packed, rust_call!('nat_rust_socket_family', packed), socktype)
  end

  def remote_address
    packed = getpeername
    socktype = rust_call!('nat_rust_socket_getsockopt', fileno, Socket::SOL_SOCKET, Socket::SO_TYPE).unpack1('i')
    Addrinfo.new(packed, rust_call!('nat_rust_socket_family', packed), socktype)
  end

  def recv(maxlen, flags = 0, outbuf = nil)
    maxlen = Integer(maxlen)
    flags = Integer(flags)
    raise TypeError, "no implicit conversion of #{outbuf.class} into String" unless outbuf.nil? || outbuf.is_a?(String)
    raise ArgumentError, 'maxlen must be positive' if maxlen <= 0
    raise ArgumentError, 'flags cannot be negative' if flags < 0

    data = nil
    until (data = rust_call!('nat_rust_socket_recv', fileno, maxlen, flags, false))
      wait_readable
    end
    return data unless outbuf

    encoding = outbuf.encoding
    outbuf.replace(data).force_encoding(encoding)
  end

  def recv_nonblock(maxlen, flags = 0, buffer = nil, exception: true)
    buffer = buffer.nil? ? String.new(encoding: Encoding::BINARY) : buffer.to_str
    rust_call!('nat_rust_io_set_nonblock', true) unless RUBY_PLATFORM.include?('linux')
    data = rust_call!('nat_rust_socket_recv', fileno, maxlen, flags, false)
    if data.nil?
      return :wait_readable unless exception

      raise IO::EAGAINWaitReadable
    end
    return nil if data.empty? && maxlen > 0

    encoding = buffer.encoding
    buffer.replace(data).force_encoding(encoding)
  end

  def send(mesg, flags, dest_sockaddr = nil)
    dest_sockaddr = dest_sockaddr.to_s if dest_sockaddr.is_a?(Addrinfo)
    rust_call!('nat_rust_socket_send', fileno, mesg, flags, dest_sockaddr)
  end

  def setsockopt(*args)
    if args.size == 1
      option = args.first
      level = option.level
      optname = option.optname
      data = option.data
    elsif args.size == 3
      level = Socket.const_name_to_i(args[0])
      optname = Socket.const_name_to_i(args[1])
      data =
        case args[2]
        when Integer
          [args[2]].pack('i')
        when String
          args[2]
        when true
          [1].pack('i')
        when false
          [0].pack('i')
        else
          raise TypeError, "#{args[2].class} can't be coerced into String"
        end
    else
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 1..3)"
    end
    rust_call!('nat_rust_socket_setsockopt', fileno, level, optname, data)
  end

  def shutdown(how = Socket::SHUT_RDWR)
    if how.is_a?(Integer)
      unless [Socket::SHUT_RD, Socket::SHUT_WR, Socket::SHUT_RDWR].include?(how)
        raise ArgumentError, "invalid shutdown mode: #{how}"
      end
    else
      unless how.is_a?(Symbol) || how.respond_to?(:to_str)
        raise TypeError, "#{how.inspect} is not a symbol nor a string"
      end

      name = how.is_a?(Symbol) ? how : how.to_str.to_sym
      how =
        case name
        when :RD, :SHUT_RD
          Socket::SHUT_RD
        when :WR, :SHUT_WR
          Socket::SHUT_WR
        when :RDWR, :SHUT_RDWR
          Socket::SHUT_RDWR
        else
          raise SocketError, "invalid shutdown mode: #{name}"
        end
    end
    rust_call!('nat_rust_socket_shutdown', fileno, how)
    nil
  end

  attr_accessor :do_not_reverse_lookup

  def read_nonblock(maxlen, *args, **kwargs)
    result = recv_nonblock(maxlen, 0, *args, **kwargs)
    raise EOFError, 'end of file reached' if result.nil? && kwargs[:exception] != false
    result
  end

  class << self
    def for_fd(fd)
      socket = allocate
      BasicSocket.instance_method(:initialize).bind_call(socket, fd)
      socket
    end

    def do_not_reverse_lookup
      case @do_not_reverse_lookup
      when nil
        true
      when false
        false
      else
        true
      end
    end

    def do_not_reverse_lookup=(do_not)
      case do_not
      when false, nil
        @do_not_reverse_lookup = false
      else
        @do_not_reverse_lookup = true
      end
    end
  end

  def connect_address
    local_address
  end
end

class IPSocket < BasicSocket
  def addr(reverse_lookup = nil)
    lookup =
      case reverse_lookup
      when nil
        !do_not_reverse_lookup
      when :numeric
        false
      when true, false
        reverse_lookup
      when :hostname
        true
      else
        raise ArgumentError, "invalid reverse_lookup flag: #{reverse_lookup.inspect}"
      end
    rust_call!('nat_rust_socket_ipaddr', getsockname, lookup)
  end

  def peeraddr(reverse_lookup = nil)
    lookup =
      case reverse_lookup
      when nil
        !do_not_reverse_lookup
      when :numeric
        false
      when true, false
        reverse_lookup
      when :hostname
        true
      else
        raise ArgumentError, "invalid reverse_lookup flag: #{reverse_lookup.inspect}"
      end
    rust_call!('nat_rust_socket_ipaddr', getpeername, lookup)
  end

  def recvfrom(maxlen, flags = 0)
    result = nil
    until (result = rust_call!('nat_rust_socket_recv', fileno, Integer(maxlen), Integer(flags), true))
      wait_readable
    end
    data, sender = result
    info = addr
    sender_port = rust_call!('nat_rust_socket_unpack_inet', sender)&.first
    if sender_port
      info[1] = sender_port
    else
      info = nil
    end
    [data, info]
  end

  class << self
    def getaddress(host)
      Socket.getaddrinfo(host, nil).dig(0, 2)
    end
  end
end

class TCPSocket < IPSocket
  # Tries each address the host resolves to until one connects, like MRI.
  # "localhost" can resolve to both ::1 and 127.0.0.1, and the server may
  # listen on only one of them.
  def initialize(host, port, local_host = nil, local_port = nil, connect_timeout: nil)
    host = host.nil? || host == '' ? '127.0.0.1' : host.to_str
    service = port.nil? ? '0' : port.is_a?(Integer) ? port.to_s : port
    remotes = rust_call!('nat_rust_socket_getaddrinfo', host, service, Socket::PF_UNSPEC, Socket::SOCK_STREAM, 0, 0)
    raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', remotes)}" if remotes.is_a?(Integer)

    timeout = -1
    unless connect_timeout.nil?
      seconds = Float(connect_timeout)
      raise ArgumentError, 'time interval must not be negative' if seconds < 0

      timeout = (seconds * 1000).to_i
    end

    locals = nil
    if local_host || local_port
      local_host = local_host.nil? || local_host == '' ? '0.0.0.0' : local_host.to_str
      local_service = local_port.nil? ? '0' : local_port.is_a?(Integer) ? local_port.to_s : local_port
      locals =
        rust_call!(
          'nat_rust_socket_getaddrinfo',
          local_host,
          local_service,
          Socket::PF_UNSPEC,
          Socket::SOCK_STREAM,
          0,
          0,
        )
      raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', locals)}" if locals.is_a?(Integer)
    end

    fd = nil
    last_error = 0
    timed_out = false
    remotes.each_with_index do |(sockaddr, family, socktype, protocol), index|
      local = nil
      if locals
        local = locals.find { |entry| entry[1] == family }
        # With no local address in this family, bind the first one only for
        # the last remote when nothing else failed, so the error is
        # EAFNOSUPPORT rather than nothing.
        next if local.nil? && !(index == remotes.size - 1 && last_error == 0)

        local ||= locals.first
      end

      begin
        trial = rust_call!('nat_rust_socket_open', family, socktype, protocol)
      rescue SystemCallError => e
        last_error = e.errno
        next
      end

      if local
        begin
          rust_call!('nat_rust_socket_setsockopt', trial, Socket::SOL_SOCKET, Socket::SO_REUSEADDR, [1].pack('i'))
          rust_call!('nat_rust_socket_bind', trial, local[0])
        rescue SystemCallError => e
          last_error = e.errno
          rust_call!('nat_rust_socket_close_fd', trial)
          next
        end
      end

      result = rust_call!('nat_rust_socket_connect', trial, sockaddr, timeout, true)
      if result == 0
        fd = trial
        break
      end
      rust_call!('nat_rust_socket_close_fd', trial)
      if result == -1
        timed_out = true
        break
      end
      last_error = result
    end

    if fd.nil?
      raise IO::TimeoutError, 'user specified timeout' if timed_out || last_error == Errno::ETIMEDOUT::Errno

      rust_call!('nat_rust_socket_raise_errno', last_error == 0 ? Errno::ECONNREFUSED::Errno : last_error)
    end

    super(fd)
    self.close_on_exec = true
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
  end

  def self.gethostbyname(hostname)
    warn('TCPSocket.gethostbyname is deprecated; use Addrinfo.getaddrinfo instead.')
    result = Addrinfo.getaddrinfo(hostname, nil, :AF_UNSPEC, :SOCK_STREAM, Socket::IPPROTO_TCP)
    [hostname, [], result[0].afamily, *result.map(&:ip_address)]
  end
end

class TCPServer < TCPSocket
  def initialize(hostname = nil, port = nil, &block)
    hostname, port = '0.0.0.0', hostname if port.nil?

    family = Socket::AF_INET
    if hostname.is_a?(String) && !hostname.empty?
      infos = rust_call!('nat_rust_socket_getaddrinfo', hostname, nil, 0, 0, 0, 0)
      raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', infos)}" if infos.is_a?(Integer)

      family = infos.dig(0, 1)
    end

    fd = rust_call!('nat_rust_socket_open', family, Socket::SOCK_STREAM, Socket::IPPROTO_TCP)
    BasicSocket.instance_method(:initialize).bind_call(self, fd, &block)
    rust_call!('nat_rust_io_set_nonblock', true)
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
    setsockopt(:SOCKET, :REUSEADDR, true)
    rust_call!('nat_rust_socket_bind', fileno, Socket.pack_sockaddr_in(port, hostname))
    listen(1)
  end

  def accept = rust_call!('nat_rust_socket_accept_io', TCPSocket, false).first

  def accept_nonblock(exception: true)
    result = rust_call!('nat_rust_socket_accept_io', TCPSocket, true)
    return result.first if result
    return :wait_readable unless exception

    raise IO::EAGAINWaitReadable
  end

  def listen(backlog) = rust_call!('nat_rust_socket_listen', fileno, backlog)

  def sysaccept = rust_call!('nat_rust_socket_accept_io', nil, false).first
end

class UDPSocket < IPSocket
  def initialize(family = Socket::AF_INET)
    fd = rust_call!('nat_rust_socket_open', Socket.const_name_to_i(family), Socket::SOCK_DGRAM, 0)
    super(fd)
    rust_call!('nat_rust_io_set_nonblock', true)
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
  end

  def bind(host, port)
    rust_call!('nat_rust_socket_bind', fileno, Socket.sockaddr_in(port, host))
  end

  def connect(host, port)
    result = rust_call!('nat_rust_socket_connect', fileno, Socket.sockaddr_in(port, host), -1, false)
    raise IO::TimeoutError, 'Connect timed out!' if result == -1

    rust_call!('nat_rust_socket_raise_errno', result) unless result == 0
    0
  end

  def recvfrom_nonblock(maxlen, flags = 0, buffer = nil, exception: true)
    buffer = buffer.nil? ? String.new(encoding: Encoding::BINARY) : buffer.to_str
    result = rust_call!('nat_rust_socket_recv', fileno, Integer(maxlen), Integer(flags), true)
    if result.nil?
      return :wait_readable unless exception

      raise IO::EAGAINWaitReadable
    end
    data, sender = result
    return nil if data.empty?

    port, ip = rust_call!('nat_rust_socket_unpack_inet', sender)
    family = rust_call!('nat_rust_socket_family', sender) == Socket::AF_INET6 ? 'AF_INET6' : 'AF_INET'
    encoding = buffer.encoding
    [buffer.replace(data).force_encoding(encoding), [family, port, ip, ip]]
  end
end

class UNIXSocket < BasicSocket
  def initialize(path)
    path = path.to_str
    raise ArgumentError, 'path name contains null byte' if !path.start_with?("\0") && path.include?("\0")

    super(rust_call!('nat_rust_socket_open', Socket::AF_UNIX, Socket::SOCK_STREAM, 0))
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
    result = rust_call!('nat_rust_socket_connect', fileno, Socket.pack_sockaddr_un(path), -1, false)
    raise IO::TimeoutError, 'Connect timed out!' if result == -1

    rust_call!('nat_rust_socket_raise_errno', result) unless result == 0
    rust_call!('nat_rust_io_set_nonblock', true)
  end

  def addr = ['AF_UNIX', rust_call!('nat_rust_socket_unpack_unix', getsockname) || '']
  def peeraddr = ['AF_UNIX', rust_call!('nat_rust_socket_unpack_unix', getpeername) || '']

  def recvfrom(maxlen, flags = 0, outbuf = nil)
    outbuf = outbuf.nil? ? String.new(encoding: Encoding::BINARY) : outbuf.to_str
    result = nil
    until (result = rust_call!('nat_rust_socket_recv', fileno, Integer(maxlen), Integer(flags), true))
      wait_readable
    end
    data, sender = result
    encoding = outbuf.encoding
    [
      outbuf.replace(data).force_encoding(encoding),
      ['AF_UNIX', rust_call!('nat_rust_socket_unpack_unix', sender) || ''],
    ]
  end

  def path
    addr[1]
  end

  class << self
    def pair(type = Socket::SOCK_STREAM, protocol = 0)
      rust_call!('nat_rust_socket_pair', Socket::AF_UNIX, Integer(type), Integer(protocol)).map { |fd| for_fd(fd) }
    end
    alias socketpair pair
  end
end

class UNIXServer < UNIXSocket
  def initialize(path, &block)
    path = path.to_str
    raise ArgumentError, 'path name contains null byte' if !path.start_with?("\0") && path.include?("\0")

    fd = rust_call!('nat_rust_socket_open', Socket::AF_UNIX, Socket::SOCK_STREAM, 0)
    BasicSocket.instance_method(:initialize).bind_call(self, fd, path: path, &block)
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
    rust_call!('nat_rust_socket_bind', fileno, Socket.pack_sockaddr_un(path))
    listen(1)
  end

  def accept = rust_call!('nat_rust_socket_accept_io', UNIXSocket, false).first

  def accept_nonblock(exception: true)
    result = rust_call!('nat_rust_socket_accept_io', UNIXSocket, true)
    return result.first if result
    return :wait_readable unless exception

    raise IO::EAGAINWaitReadable
  end

  def listen(backlog) = rust_call!('nat_rust_socket_listen', fileno, backlog)

  def sysaccept = rust_call!('nat_rust_socket_accept_io', nil, false).first
end

require_relative './socket/constants'

class Socket < BasicSocket
  Constants.constants.each { |name| const_set(name, Constants.const_get(name)) }

  SHORT_CONSTANTS = {
    DGRAM: SOCK_DGRAM,
    INET: AF_INET,
    INET6: AF_INET6,
    IP: IPPROTO_IP,
    IPV6: IPPROTO_IPV6,
    KEEPALIVE: SO_KEEPALIVE,
    LINGER: SO_LINGER,
    NODELAY: TCP_NODELAY,
    OOBINLINE: SO_OOBINLINE,
    REUSEADDR: SO_REUSEADDR,
    SOCKET: SOL_SOCKET,
    STREAM: SOCK_STREAM,
    TCP: IPPROTO_TCP,
    TTL: IP_TTL,
    TYPE: SO_TYPE,
    UDP: IPPROTO_UDP,
    UNIX: AF_UNIX,
    V6ONLY: IPV6_V6ONLY,
  }.freeze

  class ResolutionError < SocketError
  end

  class Option
    def initialize(family, level, optname, data)
      @family = Socket.const_name_to_i(family)
      @level = Socket.const_name_to_i(level)
      @optname = Socket.const_name_to_i(optname)
      @data = data
    end

    attr_reader :family, :level, :optname, :data

    alias to_s data

    class << self
      def bool(family, level, optname, data)
        Option.new(family, level, optname, [data ? 1 : 0].pack('i'))
      end

      def int(family, level, optname, data)
        Option.new(family, level, optname, [data].pack('i'))
      end

      def linger(on_off, linger)
        Option.new(0, Socket::SOL_SOCKET, Socket::SO_LINGER, [on_off ? 1 : 0, Integer(linger)].pack('i2'))
      end
    end

    def bool
      case @data.bytesize
      when 1
        @data.unpack1('C') != 0
      when 4
        @data.unpack1('i') != 0
      else
        false
      end
    end

    def int = @data.bytesize == 4 ? @data.unpack1('i') : 0

    def unpack(template) = @data.unpack(template)

    def linger
      return 0 unless @data.bytesize == 8

      on_off, seconds = @data.unpack('i2')
      [on_off != 0, seconds]
    end
  end

  class Ifaddr
    class << self
      undef_method :new
    end

    attr_reader :name, :ifindex, :flags, :addr, :netmask, :broadaddr, :dstaddr
  end

  def initialize(domain, socktype, protocol = 0)
    fd =
      rust_call!(
        'nat_rust_socket_open',
        Socket.const_name_to_i(domain, true),
        Socket.const_name_to_i(socktype, true),
        Integer(protocol),
      )
    super(fd)
    @do_not_reverse_lookup = BasicSocket.do_not_reverse_lookup
  end

  def accept
    socket, sockaddr = rust_call!('nat_rust_socket_accept_io', Socket, false)
    [socket, Addrinfo.new(sockaddr, rust_call!('nat_rust_socket_family', sockaddr), Socket::SOCK_STREAM, 0)]
  end

  def accept_nonblock(exception: true)
    result = rust_call!('nat_rust_socket_accept_io', Socket, true)
    unless result
      return :wait_readable unless exception

      raise IO::EAGAINWaitReadable
    end
    socket, sockaddr = result
    [socket, Addrinfo.new(sockaddr, rust_call!('nat_rust_socket_family', sockaddr), Socket::SOCK_STREAM, 0)]
  end

  def bind(sockaddr)
    unless sockaddr.is_a?(Addrinfo)
      raise TypeError, 'expected string or Addrinfo' unless sockaddr.is_a?(String)

      sockaddr = Addrinfo.new(sockaddr)
    end
    rust_call!('nat_rust_socket_bind', fileno, sockaddr.to_sockaddr)
  end

  def connect(remote_sockaddr, connect_timeout: nil)
    remote_sockaddr = remote_sockaddr.is_a?(Addrinfo) ? remote_sockaddr.to_s : remote_sockaddr.to_str
    timeout = -1
    unless connect_timeout.nil?
      seconds = Float(connect_timeout)
      raise ArgumentError, 'time interval must not be negative' if seconds < 0

      timeout = (seconds * 1000).to_i
    end
    result = rust_call!('nat_rust_socket_connect', fileno, remote_sockaddr, timeout, false)
    raise IO::TimeoutError, 'Connect timed out!' if result == -1

    rust_call!('nat_rust_socket_raise_errno', result) unless result == 0
    0
  end

  def listen(backlog) = rust_call!('nat_rust_socket_listen', fileno, backlog)

  def recvfrom(maxlen, flags = nil)
    maxlen = Integer(maxlen)
    flags = flags.nil? ? 0 : Integer(flags)
    family = rust_call!('nat_rust_socket_family', getsockname)
    result = nil
    until (result = rust_call!('nat_rust_socket_recv', fileno, maxlen, flags, true))
      wait_readable
    end
    data, sender = result
    socktype = rust_call!('nat_rust_socket_getsockopt', fileno, Socket::SOL_SOCKET, Socket::SO_TYPE).unpack1('i')
    return nil if data.empty? && socktype == Socket::SOCK_STREAM

    [data, Addrinfo.new(sender, family, socktype)]
  end

  def sysaccept
    fd, sockaddr = rust_call!('nat_rust_socket_accept_io', nil, false)
    [fd, Addrinfo.new(sockaddr, rust_call!('nat_rust_socket_family', sockaddr), Socket::SOCK_STREAM, 0)]
  end

  def ipv6only!
    setsockopt(:IPV6, :V6ONLY, 1) if defined?(Socket::IPV6_V6ONLY)
  end

  class << self
    def tcp_server_sockets(host = nil, port)
      addresses = Addrinfo.getaddrinfo(host, port, nil, :STREAM, nil, AI_PASSIVE)
      sockets = []
      bound_port = nil
      last_error = nil
      begin
        addresses.each do |address|
          address = Addrinfo.tcp(address.ip_address, bound_port) if bound_port
          begin
            sockets << address.listen
          rescue SystemCallError => error
            raise if bound_port && error.is_a?(Errno::EADDRINUSE)

            last_error = error
            next
          end
          bound_port = sockets.first.local_address.ip_port if port == 0 || port == '0'
        end
        raise last_error if sockets.empty?
      rescue Errno::EADDRINUSE
        sockets.each(&:close)
        raise unless bound_port

        sockets.clear
        bound_port = nil
        retry
      rescue Exception
        sockets.each(&:close)
        raise
      end
      return sockets unless block_given?

      begin
        yield sockets
      ensure
        sockets.each(&:close)
      end
    end

    def pair(domain, type, protocol = nil)
      fds =
        rust_call!(
          'nat_rust_socket_pair',
          const_name_to_i(domain),
          const_name_to_i(type),
          const_name_to_i(protocol, true),
        )
      fds.map { |fd| for_fd(fd) }
    end

    def pack_sockaddr_in(service, host)
      host = '127.0.0.1' if host.nil?
      host = '0.0.0.0' if host == Socket::INADDR_ANY || host == ''
      service =
        if service.nil?
          ''
        elsif service.is_a?(String)
          service
        elsif service.is_a?(Integer)
          service.to_s
        else
          service
        end
      raise TypeError, "no implicit conversion of #{host.class} into String" unless host.is_a?(String)

      infos = rust_call!('nat_rust_socket_getaddrinfo', host, service, Socket::PF_UNSPEC, 0, 0, 0)
      raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', infos)}" if infos.is_a?(Integer)

      infos.dig(0, 0)
    end

    def pack_sockaddr_un(path)
      raise TypeError, "wrong argument type #{path.class} (expected String)" unless path.is_a?(String)

      packed = rust_call!('nat_rust_socket_pack_unix', path)
      unless packed
        max = rust_call!('nat_rust_socket_unix_path_max')
        raise ArgumentError, "too long unix socket path (#{path.bytesize} bytes given but #{max} bytes max))"
      end
      packed
    end

    def unpack_sockaddr_in(sockaddr)
      if sockaddr.is_a?(Addrinfo)
        unless [Socket::AF_INET, Socket::AF_INET6].include?(sockaddr.afamily.to_i)
          raise ArgumentError, 'not an AF_INET/AF_INET6 sockaddr'
        end

        return sockaddr.ip_port, sockaddr.ip_address
      end
      raise TypeError, "wrong argument type #{sockaddr.class} (expected String)" unless sockaddr.is_a?(String)

      rust_call!('nat_rust_socket_unpack_inet', sockaddr) or raise ArgumentError, 'not an AF_INET/AF_INET6 sockaddr'
    end

    def unpack_sockaddr_un(sockaddr)
      if sockaddr.is_a?(Addrinfo)
        raise ArgumentError, 'not an AF_UNIX sockaddr' unless sockaddr.afamily.to_i == Socket::AF_UNIX

        return sockaddr.unix_path
      end
      raise TypeError, "wrong argument type #{sockaddr.class} (expected String)" unless sockaddr.is_a?(String)

      rust_call!('nat_rust_socket_unpack_unix', sockaddr) or raise ArgumentError, 'not an AF_UNIX sockaddr'
    end

    def getaddrinfo(nodename, servname, family = nil, socktype = nil, protocol = nil, flags = nil, reverse_lookup = nil)
      if reverse_lookup.nil?
        reverse_lookup = !BasicSocket.do_not_reverse_lookup
      elsif reverse_lookup == :numeric
        reverse_lookup = false
      end
      host =
        if nodename.nil? || nodename == ''
          nil
        elsif nodename.is_a?(String)
          nodename
        elsif nodename.respond_to?(:to_str)
          nodename.to_str
        end
      service =
        if servname.nil? || servname == ''
          '0'
        elsif servname.is_a?(Integer)
          servname.to_s
        else
          raise TypeError, "wrong argument type #{servname.class} (expected String)" unless servname.is_a?(String)

          servname
        end
      hints = [family, socktype, protocol, flags].map { |hint| const_name_to_i(hint, true) }
      infos = rust_call!('nat_rust_socket_getaddrinfo', host, service, hints[0], hints[1], hints[2], hints[3])
      raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', infos)}" if infos.is_a?(Integer)

      infos.map do |sockaddr, info_family, info_socktype, info_protocol|
        family_name, port, host_name, ip = rust_call!('nat_rust_socket_ipaddr', sockaddr, reverse_lookup)
        [family_name, port, host_name, ip, info_family, info_socktype, info_protocol]
      end
    end

    def gethostname = rust_call!('nat_rust_socket_gethostname')

    def getifaddrs
      rust_call!('nat_rust_socket_getifaddrs').map do |name, ifindex, flags, *sockaddrs|
        ifaddr = Ifaddr.allocate
        addr, netmask, broadaddr, dstaddr = sockaddrs.map { |sockaddr| sockaddr && Addrinfo.new(sockaddr) }
        ifaddr.instance_variable_set(:@name, name)
        ifaddr.instance_variable_set(:@ifindex, ifindex)
        ifaddr.instance_variable_set(:@flags, flags)
        ifaddr.instance_variable_set(:@addr, addr)
        ifaddr.instance_variable_set(:@netmask, netmask)
        ifaddr.instance_variable_set(:@broadaddr, broadaddr) if flags & Socket::IFF_BROADCAST != 0
        ifaddr.instance_variable_set(:@dstaddr, dstaddr) if flags & Socket::IFF_POINTOPOINT != 0
        ifaddr
      end
    end

    def getservbyname(name, proto = nil)
      name = name.to_str
      proto = proto.nil? ? 'tcp' : proto.to_str
      rust_call!('nat_rust_socket_getservbyname', name, proto) or raise SocketError, "no such service #{name}/#{proto}"
    end

    def getservbyport(port, proto = nil)
      port = Integer(port)
      proto = proto.nil? ? 'tcp' : proto.to_str
      rust_call!('nat_rust_socket_getservbyport', port, proto) or
        raise SocketError, "no such service for port #{port}/#{proto}"
    end

    def const_name_to_i(name, default_zero = false)
      if !name.is_a?(Integer) && !name.is_a?(String) && !name.is_a?(Symbol) && name.respond_to?(:to_str)
        converted = name.to_str
        unless converted.is_a?(String)
          raise TypeError, "can't convert #{name.class} to String (#{name.class}#to_str gives #{converted.class})"
        end

        name = converted
      end
      return name if name.is_a?(Integer)

      unless name.is_a?(String) || name.is_a?(Symbol)
        return 0 if default_zero

        raise TypeError, "#{name.class} can't be coerced into String or Integer"
      end

      symbol = name.to_sym
      return const_get(symbol, false) if const_defined?(symbol, false)

      SHORT_CONSTANTS.fetch(symbol) { raise NameError.new("uninitialized constant Socket::#{symbol}", symbol) }
    end

    alias socketpair pair
    alias sockaddr_in pack_sockaddr_in
    alias sockaddr_un pack_sockaddr_un

    def ip_address_list
      getifaddrs.map(&:addr).compact.select(&:ip?)
    end

    def tcp(host, port, local_host = nil, local_port = nil, connect_timeout: nil, open_timeout: nil)
      if open_timeout && connect_timeout
        raise ArgumentError, 'Cannot specify open_timeout along with connect_timeout or resolv_timeout'
      end
      deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + open_timeout if open_timeout
      error = nil
      Addrinfo
        .getaddrinfo(host, port, nil, :STREAM)
        .each do |address|
          socket = nil
          begin
            socket = Socket.new(address.afamily, :STREAM)
            if local_host || local_port
              local = Addrinfo.getaddrinfo(local_host, local_port || 0, address.afamily, :STREAM, 0, Socket::AI_PASSIVE)
              socket.bind(local.first)
            end
            timeout = deadline ? deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC) : connect_timeout
            raise Errno::ETIMEDOUT if timeout && timeout <= 0

            socket.connect(address.to_sockaddr, connect_timeout: timeout)
          rescue IO::TimeoutError
            socket.close
            error = Errno::ETIMEDOUT.new
            next
          rescue SystemCallError, SocketError => e
            socket&.close
            error = e
            next
          rescue Exception
            socket&.close
            raise
          end
          return socket unless block_given?

          begin
            return yield socket
          ensure
            socket.close
          end
        end
      raise error || SocketError.new('no addresses available')
    end

    def unix(path, &block)
      block_given = block_given?
      Socket
        .new(:UNIX, :STREAM)
        .tap do |socket|
          sockaddr = Socket.pack_sockaddr_un(path)
          socket.connect(sockaddr)
          if block_given
            begin
              yield socket
            ensure
              socket.close
            end
          end
        end
    end

    def unix_server_socket(path, &block)
      block_given = block_given?
      Socket
        .new(:UNIX, :STREAM)
        .tap do |socket|
          sockaddr = Socket.pack_sockaddr_un(path)
          socket.bind(sockaddr)
          if block_given
            begin
              yield socket
            ensure
              socket.close
            end
          end
        end
    end
  end
end

class Addrinfo
  attr_reader :afamily, :family, :pfamily, :protocol, :socktype, :canonname

  class << self
    def getaddrinfo(nodename, servicename, family = nil, socktype = nil, protocol = nil, flags = nil)
      node = nodename.nil? ? nil : nodename.to_str
      service = servicename.is_a?(Integer) ? servicename.to_s : servicename&.to_str
      hints = [family, socktype, protocol, flags].map { |hint| hint.nil? ? 0 : Socket.const_name_to_i(hint) }
      infos = rust_call!('nat_rust_socket_getaddrinfo', node, service, hints[0], hints[1], hints[2], hints[3])
      if infos.is_a?(Integer)
        raise Socket::ResolutionError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', infos)}"
      end

      infos.map do |sockaddr, info_family, info_socktype, info_protocol, canonname|
        new(sockaddr, info_family, info_socktype, info_protocol).tap do |info|
          info.instance_variable_set(:@canonname, canonname) if canonname
        end
      end
    end

    def ip(ip)
      packed = Socket.pack_sockaddr_in(0, ip)
      Addrinfo.new(packed, Addrinfo.new(packed).afamily, nil, Socket::IPPROTO_IP)
    end

    def tcp(ip, port)
      packed = Socket.pack_sockaddr_in(port, ip)
      Addrinfo.new(packed, Addrinfo.new(packed).afamily, Socket::SOCK_STREAM, Socket::IPPROTO_TCP)
    end

    def udp(ip, port)
      packed = Socket.pack_sockaddr_in(port, ip)
      Addrinfo.new(packed, Addrinfo.new(packed).afamily, Socket::SOCK_DGRAM, Socket::IPPROTO_UDP)
    end

    def unix(path, socktype = Socket::SOCK_STREAM)
      Addrinfo.new(Socket.pack_sockaddr_un(path), Socket::PF_UNIX, socktype)
    end
  end

  def initialize(sockaddr, family = nil, socktype = nil, protocol = 0)
    pfamily = Socket.const_name_to_i(family, true)
    socktype = Socket.const_name_to_i(socktype, true)
    afamily = Socket::AF_UNSPEC
    @protocol = protocol
    @socktype = socktype
    @pfamily = Socket::PF_UNSPEC if pfamily == 0

    # MRI resolves datagram addresses for [family, port, host] arrays when
    # no socket type is given, and the specs depend on it.
    socktype_hack = false
    unix_path = port = host = nil

    if sockaddr.is_a?(String)
      @pfamily = pfamily
      if sockaddr.empty?
        @afamily = Socket::AF_UNSPEC
        return
      end

      afamily = rust_call!('nat_rust_socket_family', sockaddr) or raise ArgumentError, 'bad sockaddr'
      case afamily
      when Socket::AF_UNIX
        unix_path = Socket.unpack_sockaddr_un(sockaddr)
      when Socket::AF_INET, Socket::AF_INET6
        port, host = Socket.unpack_sockaddr_in(sockaddr)
      end
    end

    if sockaddr.is_a?(Array)
      # ["AF_INET", 49429, "hal", "192.168.0.128"] or ["AF_UNIX", "/tmp/sock"]
      afamily = Socket.const_name_to_i(sockaddr[0], true)
      @afamily = afamily
      @pfamily = afamily
      case afamily
      when Socket::AF_UNIX
        unix_path = sockaddr[1]
      when Socket::AF_INET, Socket::AF_INET6
        port = sockaddr[1].to_int
        host = sockaddr[2].to_str
        host = sockaddr[3].to_str if sockaddr[3].is_a?(String)
      else
        raise ArgumentError, 'bad sockaddr'
      end
      socktype_hack = true
    end

    if afamily == Socket::PF_UNIX
      @afamily = Socket::AF_UNIX
      @unix_path = unix_path
      return
    end

    host = '0.0.0.0' if host.empty?
    hint_protocol = protocol.is_a?(Integer) ? protocol & 0xffff : 0
    hint_socktype = socktype
    @socktype = 0 if hint_socktype == 0
    hint_socktype = Socket::SOCK_DGRAM if socktype_hack && hint_socktype == 0
    service = port.to_s
    case hint_socktype
    when Socket::SOCK_RAW
      service = nil
      hint_protocol = 0
    when Socket::SOCK_DGRAM
      if hint_protocol != 0 && hint_protocol != Socket::IPPROTO_UDP
        raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', Socket::EAI_SOCKTYPE)}"
      end
      hint_protocol = Socket::IPPROTO_UDP
    end

    if rust_call!('nat_rust_socket_inet_pton', afamily, host) == 0
      raise SocketError, 'getaddrinfo: nodename nor servname provided, or not known'
    end

    infos = rust_call!('nat_rust_socket_getaddrinfo', host, service, afamily, hint_socktype, hint_protocol, 0)
    raise SocketError, "getaddrinfo: #{rust_call!('nat_rust_socket_gai_strerror', infos)}" if infos.is_a?(Integer)

    first, info_family, info_socktype = infos.first
    @pfamily = info_family if @pfamily.nil?
    @socktype = info_socktype if @socktype.nil?
    raise SocketError, 'getaddrinfo: Address family for hostname not supported' if info_family != afamily
    unless [Socket::AF_INET, Socket::AF_INET6].include?(info_family)
      raise SocketError, 'getaddrinfo: unrecognized result'
    end

    @afamily = info_family
    @ip_port, @ip_address = rust_call!('nat_rust_socket_unpack_inet', first)
  end

  def getnameinfo(flags = 0)
    result = rust_call!('nat_rust_socket_getnameinfo', to_sockaddr, Integer(flags))
    raise SocketError, "getnameinfo: #{rust_call!('nat_rust_socket_gai_strerror', result)}" if result.is_a?(Integer)

    result
  end

  def to_sockaddr
    case @afamily
    when Socket::AF_UNSPEC
      ''.b
    when Socket::AF_UNIX
      Socket.pack_sockaddr_un(@unix_path)
    when Socket::AF_INET, Socket::AF_INET6
      Socket.pack_sockaddr_in(@ip_port, @ip_address)
    else
      raise NotImplementedError, 'NOT YET IMPLEMENTED'
    end
  end

  alias to_s to_sockaddr

  def bind
    socket = Socket.new(afamily, socktype, protocol)
    socket.bind(to_sockaddr)
    socket
  end

  def connect(timeout: nil)
    socket = Socket.new(afamily, socktype, protocol)
    socket.connect(to_sockaddr, connect_timeout: timeout)
    if block_given?
      begin
        yield socket
      ensure
        socket.close
      end
    else
      socket
    end
  end

  def inspect
    parts = [inspect_sockaddr]
    if ip?
      if protocol == Socket::IPPROTO_TCP
        parts << 'TCP'
      elsif protocol == Socket::IPPROTO_UDP
        parts << 'UDP'
      end
    elsif unix?
      if socktype == Socket::SOCK_STREAM
        parts << 'SOCK_STREAM'
      elsif socktype == Socket::SOCK_DGRAM
        parts << 'SOCK_DGRAM'
      end
    end
    "#<Addrinfo: #{parts.join(' ')}>"
  end

  def inspect_sockaddr
    if afamily == Socket::AF_UNSPEC
      'empty-sockaddr'
    elsif ipv4?
      @ip_port.nil? || @ip_port.zero? ? ip_address : "#{ip_address}:#{ip_port}"
    elsif ipv6?
      @ip_port.nil? || @ip_port.zero? ? ip_address : "[#{ip_address}]:#{ip_port}"
    elsif unix?
      unix_path.start_with?('/') ? unix_path : "UNIX #{unix_path}"
    end
  end

  def ip_address
    raise SocketError, 'need IPv4 or IPv6 address' unless @ip_address
    @ip_address
  end

  def ip_port
    raise SocketError, 'need IPv4 or IPv6 address' unless @ip_port
    @ip_port
  end

  def ip_unpack
    [ip_address, ip_port]
  end

  def ipv4_loopback?
    ipv4? && ip_address.split('.')[0] == '127'
  end

  def ipv4_multicast?
    ipv4? && (224..239).cover?(ip_address.split('.')[0].to_i)
  end

  def ipv4_private?
    return false unless ipv4?
    parts = ip_address.split('.').map(&:to_i)
    parts[0] == 10 || (parts[0] == 172 && (16..31).cover?(parts[1])) || (parts[0] == 192 && parts[1] == 168)
  end

  def ipv4?
    afamily == Socket::AF_INET
  end

  def ipv6?
    afamily == Socket::AF_INET6
  end

  def ipv6_loopback?
    ipv6? && ip_address == '::1'
  end

  def ip?
    ipv4? || ipv6?
  end

  def listen(backlog = Socket::SOMAXCONN)
    sock = Socket.new(pfamily, socktype, protocol)
    begin
      sock.ipv6only! if ipv6?
      sock.setsockopt(:SOCKET, :REUSEADDR, 1) if pfamily != Socket::PF_UNIX
      sock.bind(self)
      sock.listen(backlog)
    rescue Exception
      sock.close
      raise
    end
    if block_given?
      begin
        yield sock
      ensure
        sock.close
      end
    else
      sock
    end
  end

  def marshal_dump
    afamily =
      Socket
        .constants
        .grep(/^AF_/)
        .grep_v(/^AF_LOCAL$/)
        .to_h { [Socket.const_get(it), it.to_s] }
        .fetch(self.afamily, self.afamily)
    addr =
      if ip?
        [ip_address, ip_port.to_s]
      elsif unix?
        unix_path
      end
    pfamily =
      Socket
        .constants
        .grep(/^PF_/)
        .grep_v(/^PF_LOCAL$/)
        .to_h { [Socket.const_get(it), it.to_s] }
        .fetch(self.pfamily, self.pfamily)
    socktype =
      Socket.constants.grep(/^SOCK_/).to_h { [Socket.const_get(it), it.to_s] }.fetch(self.socktype, self.socktype)
    protocol =
      if ip?
        Socket.constants.grep(/^IPPROTO/).to_h { [Socket.const_get(it), it.to_s] }.fetch(self.protocol, self.protocol)
      else
        self.protocol
      end
    [afamily, addr, pfamily, socktype, protocol, canonname, canonname]
  end

  def marshal_load(data)
    @afamily = data[0].is_a?(String) ? Socket.const_get(data[0].to_sym) : data[0]
    @pfamily = data[2].is_a?(String) ? Socket.const_get(data[2].to_sym) : data[2]
    @socktype = data[3].is_a?(String) ? Socket.const_get(data[3].to_sym) : data[3]
    @protocol = data[4].is_a?(String) ? Socket.const_get(data[4].to_sym) : data[4]
    if ip?
      @ip_address = data[1][0]
      @ip_port = Integer(data[1][1])
      @canonname = data[5]
    elsif unix?
      @unix_path = data[1]
    end
    self
  end

  def unix?
    afamily == Socket::AF_UNIX
  end

  def unix_path
    raise SocketError, 'need AF_UNIX address' unless unix?
    @unix_path
  end
end
