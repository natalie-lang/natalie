require 'minitest/autorun'
require 'open3'
require 'tmpdir'

class RuntimeStringBufferTest < Minitest::Test
  def test_growth_preserves_contents_and_reports_allocation_errors
    source = File.expand_path('../../src/string_buffer.rs', __dir__)
    allocation = File.expand_path('../../src/allocation.rs', __dir__)
    Dir.mktmpdir('natalie-string-buffer') do |dir|
      fixture = File.join(dir, 'test.rs')
      executable = File.join(dir, 'test')
      File.write(fixture, <<~RUST)
        extern crate alloc;
        #[path = #{source.inspect}]
        mod string_buffer;
        #[path = #{allocation.inspect}]
        mod allocation;

        use allocation::AllocationError::{AllocationFailed, CapacityOverflow};
        use string_buffer::StringBuffer;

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
            let mut buffer = StringBuffer::new();
            assert!(!buffer.is_allocated());
            buffer.set_slice(b"abc").unwrap();
            assert_eq!(buffer.as_slice(), b"abc");

            assert_eq!(buffer.reserve(usize::MAX), Err(CapacityOverflow));
            assert_eq!(buffer.resize_zeroed(usize::MAX), Err(CapacityOverflow));
            assert_eq!(buffer.resize_content(usize::MAX), Err(CapacityOverflow));
            assert_eq!(buffer.as_slice(), b"abc");

            FAIL_ALLOCATION.store(true, Ordering::SeqCst);
            assert_eq!(buffer.reserve(32), Err(AllocationFailed));
            assert_eq!(buffer.resize_zeroed(32), Err(AllocationFailed));
            assert_eq!(buffer.resize_content(32), Err(AllocationFailed));
            assert_eq!(buffer.set_slice(&[b'x'; 32]), Err(AllocationFailed));
            assert_eq!(buffer.insert_slice(1, &[b'x'; 32]), Err(AllocationFailed));
            assert_eq!(buffer.as_slice(), b"abc");
            assert_eq!(unsafe { buffer.as_ptr().add(buffer.len()).read() }, 0);
            FAIL_ALLOCATION.store(false, Ordering::SeqCst);

            buffer.insert_slice(1, &[b'x'; 32]).unwrap();
            assert_eq!(buffer.len(), 35);
            assert_eq!(&buffer.as_slice()[..2], b"ax");
            assert_eq!(&buffer.as_slice()[33..], b"bc");
            assert_eq!(unsafe { buffer.as_ptr().add(buffer.len()).read() }, 0);

            FAIL_ALLOCATION.store(true, Ordering::SeqCst);
            assert_eq!(buffer.reserve(buffer.capacity() + 1), Err(AllocationFailed));
            assert_eq!(buffer.set_slice(&[b'y'; 4096]), Err(AllocationFailed));
            assert_eq!(buffer.len(), 35);
            assert_eq!(&buffer.as_slice()[33..], b"bc");
            assert_eq!(unsafe { buffer.as_ptr().add(buffer.len()).read() }, 0);
            FAIL_ALLOCATION.store(false, Ordering::SeqCst);

            buffer.set_slice(b"ok").unwrap();
            buffer.resize_content(4).unwrap();
            assert_eq!(buffer.as_slice(), b"ok\\0\\0");
            buffer.resize_zeroed(3).unwrap();
            assert_eq!(buffer.as_slice(), b"\\0\\0\\0");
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
