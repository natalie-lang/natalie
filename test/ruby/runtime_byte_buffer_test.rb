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

        use std::alloc::{GlobalAlloc, Layout, System};
        use std::sync::atomic::{AtomicBool, Ordering};

        struct Allocator;
        static FAIL_ALLOCATION: AtomicBool = AtomicBool::new(false);

        unsafe impl GlobalAlloc for Allocator {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                if FAIL_ALLOCATION.load(Ordering::SeqCst) {
                    std::ptr::null_mut()
                } else {
                    unsafe { System.alloc(layout) }
                }
            }

            unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
                unsafe { System.dealloc(pointer, layout) };
            }
        }

        #[global_allocator]
        static ALLOCATOR: Allocator = Allocator;

        fn main() {
            let mut bytes = byte_buffer::Bytes::new();
            bytes.extend(b"ab").unwrap();
            bytes.extend_zeroed(3).unwrap();
            assert_eq!(&*bytes, b"ab\\0\\0\\0");
            bytes.extend_zeroed(0).unwrap();
            assert_eq!(&*bytes, b"ab\\0\\0\\0");

            assert!(bytes.extend_zeroed(usize::MAX).is_err());
            assert_eq!(&*bytes, b"ab\\0\\0\\0");

            // An allocation error leaves the buffer usable, without a sticky failure flag.
            bytes.push(b'c').unwrap();
            bytes.insert(1, b'd').unwrap();
            assert_eq!(&*bytes, b"adb\\0\\0\\0c");
            bytes.insert(usize::MAX, b'e').unwrap();
            assert_eq!(&*bytes, b"adb\\0\\0\\0ce");
            assert!(bytes.extend_zeroed(usize::MAX - bytes.len() + 1).is_err());
            assert_eq!(&*bytes, b"adb\\0\\0\\0ce");

            let mut empty = byte_buffer::Bytes::new();
            empty.extend_zeroed(0).unwrap();
            assert!(empty.extend_zeroed(usize::MAX).is_err());
            assert!(empty.is_empty());

            FAIL_ALLOCATION.store(true, Ordering::SeqCst);
            assert!(empty.push(b'a').is_err());
            assert!(empty.extend(b"ab").is_err());
            assert!(empty.insert(0, b'a').is_err());
            assert!(empty.extend_zeroed(3).is_err());
            assert!(empty.is_empty());
            FAIL_ALLOCATION.store(false, Ordering::SeqCst);
            empty.push(b'a').unwrap();
            empty.extend(b"b").unwrap();
            empty.insert(1, b'c').unwrap();
            empty.extend_zeroed(1).unwrap();
            assert_eq!(&*empty, b"acb\\0");
        }
      RUST
      %w[0 3].each do |optimization|
        stdout, stderr, status =
          Open3.capture3(
            ENV.fetch('RUSTC', 'rustc'),
            '--edition=2021',
            '-Dunused-must-use',
            '-C',
            "opt-level=#{optimization}",
            '-o',
            executable,
            fixture,
          )
        assert status.success?, stdout + stderr
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stdout + stderr
      end
    end
  end
end
