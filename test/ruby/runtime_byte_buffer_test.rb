require 'minitest/autorun'
require 'open3'
require 'tmpdir'

class RuntimeByteBufferTest < Minitest::Test
  def test_zero_extension_preserves_contents_and_reports_capacity_failure
    source = File.expand_path('../../src/byte_buffer.rs', __dir__)
    Dir.mktmpdir('natalie-byte-buffer') do |dir|
      fixture = File.join(dir, 'test.rs')
      executable = File.join(dir, 'test')
      File.write(fixture, <<~RUST)
        extern crate alloc;
        #[path = #{source.inspect}]
        mod byte_buffer;

        fn main() {
            let mut bytes = byte_buffer::Bytes::new();
            bytes.extend(b"ab");
            bytes.extend_zeroed(3);
            assert_eq!(&*bytes, b"ab\\0\\0\\0");
            bytes.extend_zeroed(0);
            assert_eq!(&*bytes, b"ab\\0\\0\\0");
            assert!(!bytes.failed);

            bytes.extend_zeroed(usize::MAX);
            assert!(bytes.failed);
            assert_eq!(&*bytes, b"ab\\0\\0\\0");
        }
      RUST
      stdout, stderr, status = Open3.capture3(ENV.fetch('RUSTC', 'rustc'), '--edition=2021', '-o', executable, fixture)
      assert status.success?, stdout + stderr
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stdout + stderr
    end
  end
end
