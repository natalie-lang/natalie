use crate::{Status, Value};
use core::{
    ffi::{c_int, c_void},
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

// The C++ visitor borrows an opaque handle during collection.
struct MarkStack {
    heap: *const HeapStorage,
    pending: CellList,
    stack_cells: CellList,
    stack_mark_offset: usize,
}

struct CellList {
    cells: *mut *const c_void,
    length: usize,
    capacity: usize,
}

#[repr(C)]
pub(crate) struct SweepStats {
    live: usize,
    dead: usize,
}

struct Allocator {
    cell_size: usize,
    registry: BlockRegistry,
    free_blocks: *mut BlockSlots,
}

impl Allocator {
    const fn new(cell_size: usize) -> Self {
        Self {
            cell_size,
            registry: BlockRegistry {
                by_address: core::ptr::null_mut(),
                first: core::ptr::null_mut(),
                count: 0,
                capacity: 0,
            },
            free_blocks: core::ptr::null_mut(),
        }
    }
}

const ALLOCATOR_COUNT: usize = 5;

pub(crate) struct HeapStorage {
    allocators: [Allocator; ALLOCATOR_COUNT],
    cell_alignment: usize,
    free_cells: usize,
    total_cells: usize,
    allocations_since_check: usize,
    lowest_address: usize,
    highest_address: usize,
    gc_enabled: AtomicBool,
    collect_all_at_exit: AtomicBool,
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_create_heap_storage(cell_alignment: usize) -> *mut HeapStorage {
    let heap = unsafe { malloc(size_of::<HeapStorage>()) }.cast::<HeapStorage>();
    if !heap.is_null() {
        unsafe {
            heap.write(HeapStorage {
                allocators: [
                    Allocator::new(64),
                    Allocator::new(128),
                    Allocator::new(256),
                    Allocator::new(512),
                    Allocator::new(1024),
                ],
                cell_alignment,
                free_cells: 0,
                total_cells: 0,
                allocations_since_check: 0,
                lowest_address: usize::MAX,
                highest_address: 0,
                gc_enabled: AtomicBool::new(false),
                collect_all_at_exit: AtomicBool::new(false),
            });
        }
    }
    heap
}

// These flags can be queried outside the heap lock. The native lock still
// protects the heap contents.
fn read_gc_flag(flag: &AtomicBool) -> bool {
    // Without optimization, core's load emits a panic reference for invalid
    // orderings. The standalone runtime object cannot link that handler.
    if cfg!(debug_assertions) {
        flag.fetch_or(false, Ordering::Relaxed)
    } else {
        flag.load(Ordering::Relaxed)
    }
}

/// # Safety
///
/// The heap stays live throughout the read.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_gc_enabled(heap: *const HeapStorage) -> bool {
    read_gc_flag(unsafe { &(*heap).gc_enabled })
}

/// # Safety
///
/// The heap stays live throughout the exchange.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_gc_enabled(heap: *mut HeapStorage, enabled: bool) -> bool {
    unsafe { (*heap).gc_enabled.swap(enabled, Ordering::Relaxed) }
}

/// # Safety
///
/// The heap stays live throughout the read.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_collect_all_at_exit(heap: *const HeapStorage) -> bool {
    read_gc_flag(unsafe { &(*heap).collect_all_at_exit })
}

/// # Safety
///
/// The heap stays live throughout the write.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_collect_all_at_exit(heap: *mut HeapStorage, collect: bool) {
    unsafe { (*heap).collect_all_at_exit.swap(collect, Ordering::Relaxed) };
}

#[repr(u8)]
pub(crate) enum AllocationAction {
    None,
    Collect,
    CollectAndReset,
    UnsupportedSize,
    OutOfMemory,
}

fn heap_size_class(size: usize) -> usize {
    match size {
        0..=64 => 0,
        65..=128 => 1,
        129..=256 => 2,
        257..=512 => 3,
        513..=1024 => 4,
        _ => usize::MAX,
    }
}

// The caller keeps the heap live under the heap lock. Returns null for a
// size outside the configured allocation classes.
unsafe fn allocator_for(heap: *mut HeapStorage, size: usize) -> *mut Allocator {
    let index = heap_size_class(size);
    if index >= ALLOCATOR_COUNT {
        return core::ptr::null_mut();
    }
    unsafe { core::ptr::addr_of_mut!((*heap).allocators).cast::<Allocator>().add(index) }
}

/// # Safety
///
/// The heap lock protects the initialized allocation state.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_prepare_heap_allocation(
    heap: *mut HeapStorage,
    size: usize,
    always_collect: bool,
) -> AllocationAction {
    const CHECK_INTERVAL: usize = 1_000;
    const MIN_FREE_PERCENT: usize = 5;
    const INITIAL_BLOCKS: usize = 10;

    let allocator = unsafe { allocator_for(heap, size) };
    if allocator.is_null() {
        return AllocationAction::UnsupportedSize;
    }
    if unsafe { (*allocator).registry.first.is_null() } {
        let mut remaining = INITIAL_BLOCKS;
        while remaining != 0 {
            if !unsafe { grow_allocator(heap, allocator) } {
                return AllocationAction::OutOfMemory;
            }
            remaining = remaining.wrapping_sub(1);
        }
    }
    if !unsafe { nat_rust_gc_enabled(heap) } {
        return AllocationAction::None;
    }
    if always_collect {
        return AllocationAction::Collect;
    }
    let previous_count = unsafe { (*heap).allocations_since_check };
    unsafe { (*heap).allocations_since_check = previous_count.wrapping_add(1) };
    if previous_count < CHECK_INTERVAL {
        return AllocationAction::None;
    }
    let free_percent = unsafe { (*heap).free_cells.wrapping_mul(100).checked_div((*heap).total_cells) };
    if free_percent.is_some_and(|percent| percent < MIN_FREE_PERCENT) {
        // The caller resets the counter after collection completes.
        return AllocationAction::CollectAndReset;
    }
    unsafe { (*heap).allocations_since_check = 0 };
    AllocationAction::None
}

/// # Safety
///
/// The heap lock protects the initialized allocation state and the scheduled
/// collection has completed.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_finish_heap_allocation_check(
    heap: *mut HeapStorage,
) {
    unsafe { (*heap).allocations_since_check = 0 };
}

/// # Safety
///
/// The heap lock protects the live heap and both output slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_heap_counts(
    heap: *const HeapStorage,
    free_cells: *mut usize,
    total_cells: *mut usize,
) {
    unsafe {
        free_cells.write((*heap).free_cells);
        total_cells.write((*heap).total_cells);
    }
}

const HEAP_BLOCK_SIZE: usize = 32 * 1024;
const MAX_BLOCK_SLOTS: usize = HEAP_BLOCK_SIZE / 64;
const MARK_WORDS: usize = MAX_BLOCK_SLOTS / 64;

#[repr(C)]
struct FreeSlot {
    next: *mut FreeSlot,
    index: usize,
}

struct OccupiedCells {
    block: *mut HeapBlock,
    next: usize,
}

impl OccupiedCells {
    // The block stays allocated while this cursor is in use.
    unsafe fn next(&mut self) -> Option<(usize, *mut c_void)> {
        let slots = unsafe { core::ptr::addr_of!((*self.block).slots) };
        let occupied = unsafe { core::ptr::addr_of!((*slots).occupied).cast::<bool>() };
        while self.next < unsafe { (*slots).total_count } {
            let slot = self.next;
            self.next = slot.wrapping_add(1);
            if unsafe { occupied.add(slot).read() } {
                let stride = unsafe { (*slots).cell_size };
                let cell = unsafe { HeapBlock::memory(self.block).add(slot.wrapping_mul(stride)) };
                return Some((slot, cell.cast()));
            }
        }
        None
    }
}

#[repr(C)]
struct BlockSlots {
    next_free_block: *mut BlockSlots,
    free_list: *mut FreeSlot,
    cell_size: usize,
    total_count: usize,
    free_count: usize,
    on_free_list: bool,
    occupied: [bool; MAX_BLOCK_SLOTS],
    marks: [u64; MARK_WORDS],
}

#[repr(C)]
struct HeapBlock {
    slots: BlockSlots,
    next_registered: *mut HeapBlock,
    memory_offset: usize,
}

impl HeapBlock {
    unsafe fn memory(block: *const Self) -> *mut u8 {
        unsafe { block.cast::<u8>().add((*block).memory_offset).cast_mut() }
    }
}

#[repr(C)]
struct BlockRegistry {
    by_address: *mut *mut HeapBlock,
    first: *mut HeapBlock,
    count: usize,
    capacity: usize,
}

impl BlockRegistry {
    fn find(&self, address: usize) -> *mut HeapBlock {
        let index = self.lower_bound(address);
        if index < self.count {
            let block = unsafe { self.by_address.add(index).read() };
            if block as usize == address {
                return block;
            }
        }
        core::ptr::null_mut()
    }

    fn lower_bound(&self, address: usize) -> usize {
        let mut start = 0;
        let mut end = self.count;
        while start < end {
            let middle = start.wrapping_add(end.wrapping_sub(start) / 2);
            let block = unsafe { self.by_address.add(middle).read() };
            if (block as usize) < address {
                start = middle.wrapping_add(1);
            } else {
                end = middle;
            }
        }
        start
    }

    fn grow(&mut self) -> bool {
        const MAX_BLOCKS: usize = isize::MAX as usize / size_of::<*mut c_void>();
        if self.capacity == MAX_BLOCKS {
            return false;
        }
        let capacity = self.capacity.saturating_mul(2).max(16).min(MAX_BLOCKS);
        let bytes = capacity.wrapping_mul(size_of::<*mut c_void>());
        let blocks = unsafe { realloc(self.by_address.cast(), bytes) }.cast::<*mut HeapBlock>();
        if blocks.is_null() {
            return false;
        }
        self.by_address = blocks;
        self.capacity = capacity;
        true
    }
}

fn memory_offset(cell_alignment: usize) -> usize {
    let alignment = cell_alignment.max(core::mem::align_of::<FreeSlot>());
    let mask = alignment.wrapping_sub(1);
    size_of::<HeapBlock>().wrapping_add(mask) & !mask
}

/// # Safety
///
/// The caller holds the heap lock. The registry and free list belong to
/// the same allocator. Cell size and alignment describe a native cell slot.
unsafe fn add_heap_block(
    registry: *mut BlockRegistry,
    free_blocks: *mut *mut BlockSlots,
    cell_size: usize,
    cell_alignment: usize,
) -> *mut HeapBlock {
    let registry = unsafe { &mut *registry };
    let offset = memory_offset(cell_alignment);
    let Some(memory_size) = HEAP_BLOCK_SIZE.checked_sub(offset) else {
        return core::ptr::null_mut();
    };
    let alignment = cell_alignment.max(core::mem::align_of::<FreeSlot>());
    if cell_size < size_of::<FreeSlot>() || cell_size & alignment.wrapping_sub(1) != 0 {
        return core::ptr::null_mut();
    }
    let Some(total_count) = memory_size.checked_div(cell_size) else {
        return core::ptr::null_mut();
    };
    if total_count == 0 || total_count > MAX_BLOCK_SLOTS {
        return core::ptr::null_mut();
    }
    if registry.count == registry.capacity && !registry.grow() {
        return core::ptr::null_mut();
    }
    let block = unsafe { aligned_alloc(HEAP_BLOCK_SIZE, HEAP_BLOCK_SIZE) }.cast::<HeapBlock>();
    if block.is_null() {
        return block;
    }
    unsafe {
        core::ptr::addr_of_mut!((*block).memory_offset).write(offset);
        core::ptr::addr_of_mut!((*block).next_registered).write(registry.first);
        let slots = core::ptr::addr_of_mut!((*block).slots);
        init_block_slots(
            slots,
            block.cast::<u8>().add(offset),
            memory_size,
            cell_size,
            total_count,
        );
        link_free_block(free_blocks, slots);
    }
    let index = registry.lower_bound(block as usize);
    let following = registry.count.wrapping_sub(index);
    let insertion = unsafe { registry.by_address.add(index) };
    unsafe {
        memmove(
            insertion.add(1).cast(),
            insertion.cast(),
            following.wrapping_mul(size_of::<*mut c_void>()),
        );
        insertion.write(block);
    }
    // Prepending leaves a sweep already walking the chain undisturbed.
    registry.first = block;
    registry.count = registry.count.wrapping_add(1);
    block
}

unsafe fn grow_allocator(heap: *mut HeapStorage, allocator: *mut Allocator) -> bool {
    let block = unsafe {
        add_heap_block(
            core::ptr::addr_of_mut!((*allocator).registry),
            core::ptr::addr_of_mut!((*allocator).free_blocks),
            (*allocator).cell_size,
            (*heap).cell_alignment,
        )
    };
    if block.is_null() {
        return false;
    }
    unsafe {
        let capacity = (*block).slots.total_count;
        (*heap).free_cells = (*heap).free_cells.wrapping_add(capacity);
        (*heap).total_cells = (*heap).total_cells.wrapping_add(capacity);
        (*heap).lowest_address = (*heap).lowest_address.min(block as usize);
        let end = (block as usize).wrapping_add(HEAP_BLOCK_SIZE);
        (*heap).highest_address = (*heap).highest_address.max(end);
    }
    true
}

impl BlockSlots {
    fn take_free_slot(&mut self) -> *mut c_void {
        let node = self.free_list;
        if node.is_null() {
            return core::ptr::null_mut();
        }
        let free = unsafe { node.read() };
        self.free_list = free.next;
        self.free_count = self.free_count.wrapping_sub(1);
        unsafe { self.occupied.as_mut_ptr().add(free.index).write(true) };
        node.cast()
    }

    fn index_of(&self, memory: *const u8, address: usize) -> Option<usize> {
        // A conservative candidate may be an arbitrary machine word.
        let offset = address.checked_sub(memory as usize)?;
        let index = offset.checked_div(self.cell_size)?;
        if index < self.total_count && index.wrapping_mul(self.cell_size) == offset {
            Some(index)
        } else {
            None
        }
    }

    // The address must be an empty slot able to hold a FreeSlot.
    unsafe fn link_free_slot(&mut self, cell: *mut u8, index: usize) {
        let node = cell.cast::<FreeSlot>();
        unsafe {
            node.write(FreeSlot {
                next: self.free_list,
                index,
            })
        };
        self.free_list = node;
    }
}

/// # Safety
///
/// The caller provides unused storage for the block header and its cell area.
/// The cell count fits the occupancy map and the stride fits and aligns a
/// FreeSlot. The initialized block stays at a fixed address.
unsafe fn init_block_slots(
    slots: *mut BlockSlots,
    memory: *mut u8,
    memory_size: usize,
    cell_size: usize,
    total_count: usize,
) {
    unsafe {
        memset(memory.cast(), 0, memory_size);
        slots.write(BlockSlots {
            next_free_block: core::ptr::null_mut(),
            free_list: core::ptr::null_mut(),
            cell_size,
            total_count,
            free_count: total_count,
            on_free_list: false,
            occupied: [false; MAX_BLOCK_SLOTS],
            marks: [0; MARK_WORDS],
        });
    }
    let slots = unsafe { &mut *slots };
    let mut index = total_count;
    while index != 0 {
        index = index.wrapping_sub(1);
        let cell = unsafe { memory.add(index.wrapping_mul(cell_size)) };
        unsafe { slots.link_free_slot(cell, index) };
    }
}

/// # Safety
///
/// The heap lock protects the allocator's list. The block has a free slot,
/// belongs to this allocator, and stays live while linked.
unsafe fn link_free_block(head: *mut *mut BlockSlots, slots: *mut BlockSlots) {
    let block = unsafe { &mut *slots };
    if block.on_free_list {
        return;
    }
    block.next_free_block = unsafe { head.read() };
    block.on_free_list = true;
    unsafe { head.write(slots) };
}

/// # Safety
///
/// The heap lock protects the allocator's list. Every linked block has free
/// slots. The caller constructs its cell in place before releasing the lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_take_heap_slot(
    heap: *mut HeapStorage,
    size: usize,
) -> *mut c_void {
    let allocator = unsafe { allocator_for(heap, size) };
    if allocator.is_null() {
        return core::ptr::null_mut();
    }
    let head = unsafe { core::ptr::addr_of_mut!((*allocator).free_blocks) };
    if unsafe { head.read().is_null() } && !unsafe { grow_allocator(heap, allocator) } {
        return core::ptr::null_mut();
    }
    let Some(slots) = (unsafe { head.read().as_mut() }) else {
        return core::ptr::null_mut();
    };
    let cell = slots.take_free_slot();
    if slots.free_count == 0 {
        unsafe { head.write(slots.next_free_block) };
        slots.next_free_block = core::ptr::null_mut();
        slots.on_free_list = false;
    }
    if !cell.is_null() {
        unsafe { (*heap).free_cells = (*heap).free_cells.wrapping_sub(1) };
    }
    cell
}

// The caller hid the slot from scans and destroyed its native cell.
unsafe fn finish_release_slot(
    slots: *mut BlockSlots,
    cell: *mut u8,
    index: usize,
) {
    let slots = unsafe { &mut *slots };
    unsafe {
        memset(cell.cast(), 0, slots.cell_size);
        slots.link_free_slot(cell, index);
    }
    slots.free_count = slots.free_count.wrapping_add(1);
}

impl HeapStorage {
    fn find_root(&self, word: usize) -> Option<*mut c_void> {
        let (block, slot) = self.find_slot(word)?;
        let slots = unsafe { &(*block).slots };
        if unsafe { slots.occupied.as_ptr().add(slot).read() } {
            let memory = unsafe { HeapBlock::memory(block) };
            return Some(unsafe { memory.add(slot.wrapping_mul(slots.cell_size)).cast() });
        }
        None
    }

    fn find_slot(&self, word: usize) -> Option<(*mut HeapBlock, usize)> {
        if word == 0 || word & 0b111 != 0 || word < self.lowest_address || word > self.highest_address {
            return None;
        }
        let address = word & !HEAP_BLOCK_SIZE.wrapping_sub(1);
        for allocator in &self.allocators {
            let block = allocator.registry.find(address);
            if !block.is_null() {
                let slots = unsafe { &(*block).slots };
                let memory = unsafe { HeapBlock::memory(block) };
                let slot = slots.index_of(memory, word)?;
                return Some((block, slot));
            }
        }
        None
    }
}

/// # Safety
///
/// The caller holds the heap lock. The heap owns live registries and blocks.
/// The input contains count initialized words and the
/// output has room for up to count cell pointers.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_roots(
    heap: *const HeapStorage,
    words: *const usize,
    count: usize,
    roots: *mut *mut c_void,
) -> usize {
    let heap = unsafe { &*heap };
    let mut index = 0;
    let mut found = 0usize;
    while index < count {
        let word = unsafe { words.add(index).read() };
        if let Some(root) = heap.find_root(word) {
            unsafe { roots.add(found).write(root) };
            found = found.wrapping_add(1);
        }
        index = index.wrapping_add(1);
    }
    found
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn aligned_alloc(alignment: usize, size: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, size: usize) -> *mut c_void;
    fn memset(address: *mut c_void, value: c_int, size: usize) -> *mut c_void;
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
}

/// # Safety
///
/// The native caller keeps the environment, argument frame, and outcome
/// slots live across validation and collection. The bridge captures errors.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_gc_start(
    env: *mut c_void,
    args: *const c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let status = unsafe { nat_rust_gc_validate_start(env, args, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    // All supported keyword combinations run the same synchronous collector.
    collect(native_exception, payload)
}

// Non-heap cells use their temporary C++ mark bit while workers are paused.
unsafe fn stack_mark_bit(cell: *const c_void, mark_offset: usize) -> *mut bool {
    unsafe { cell.cast::<u8>().add(mark_offset).cast_mut().cast() }
}

unsafe fn mark_word(block: *mut HeapBlock, slot: usize) -> (*mut u64, u64) {
    let marks = unsafe { core::ptr::addr_of_mut!((*block).slots.marks).cast::<u64>() };
    (unsafe { marks.add(slot >> 6) }, 1u64.rotate_left(slot as u32))
}

/// # Safety
///
/// The caller holds the heap lock and owns the initialized heap.
unsafe fn clear_heap_marks(heap: *const HeapStorage) {
    for allocator in unsafe { &(*heap).allocators } {
        let mut block = allocator.registry.first;
        while !block.is_null() {
            unsafe { core::ptr::addr_of_mut!((*block).slots.marks).write([0; MARK_WORDS]) };
            block = unsafe { (*block).next_registered };
        }
    }
}

/// # Safety
///
/// The caller holds the heap lock and destroys this registry exactly once.
unsafe fn drop_block_registry(registry: *mut BlockRegistry) {
    let mut block = unsafe { (*registry).first };
    while !block.is_null() {
        let next = unsafe { (*block).next_registered };
        let mut cells = OccupiedCells { block, next: 0 };
        let occupied = unsafe { core::ptr::addr_of_mut!((*block).slots.occupied).cast::<bool>() };
        while let Some((slot, cell)) = unsafe { cells.next() } {
            unsafe {
                occupied.add(slot).write(false);
                nat_rust_drop_rust_cell(cell);
            }
        }
        unsafe { free(block.cast()) };
        block = next;
    }
    unsafe { free((*registry).by_address.cast()) };
}

/// # Safety
///
/// The caller exclusively owns the heap under its lock and destroys it once.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_heap_storage(heap: *mut HeapStorage) {
    let allocators = unsafe { core::ptr::addr_of_mut!((*heap).allocators).cast::<Allocator>() };
    let mut index = 0;
    while index < ALLOCATOR_COUNT {
        let allocator = unsafe { allocators.add(index) };
        unsafe { drop_block_registry(core::ptr::addr_of_mut!((*allocator).registry)) };
        index = index.wrapping_add(1);
    }
    unsafe { free(heap.cast()) };
}

/// # Safety
///
/// The registry and all registered blocks stay live during the count.
unsafe fn registry_used_cells(
    registry: *const BlockRegistry,
) -> usize {
    let mut block = unsafe { (*registry).first };
    let mut total = 0usize;
    while !block.is_null() {
        let slots = unsafe { &(*block).slots };
        total = total.wrapping_add(slots.total_count.wrapping_sub(slots.free_count));
        block = unsafe { (*block).next_registered };
    }
    total
}

/// # Safety
///
/// The heap and all registered blocks stay live during the count.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_heap_used_cells(heap: *const HeapStorage) -> usize {
    let mut total = 0usize;
    for allocator in unsafe { &(*heap).allocators } {
        total = total.wrapping_add(unsafe { registry_used_cells(&allocator.registry) });
    }
    total
}

/// # Safety
///
/// The registry and its cells stay live during inspection. The output
/// slots stay writable for the duration of the native callbacks.
unsafe fn dump_registry(
    registry: *const BlockRegistry,
    only_large: bool,
    total: *mut i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { (*registry).first };
    while !block.is_null() {
        let mut cells = OccupiedCells { block, next: 0 };
        while let Some((_, cell)) = unsafe { cells.next() } {
            let _ = (only_large, native_exception, payload);
            unsafe { describe_cell(cell) };
            unsafe { total.write(total.read().wrapping_add(1)) };
        }
        block = unsafe { (*block).next_registered };
    }
    Status::Ok
}

/// # Safety
///
/// The heap and its cells stay live during inspection. Output slots stay
/// writable across the native callbacks.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_dump_heap(
    heap: *const HeapStorage,
    only_large: bool,
    total: *mut i64,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let allocators = unsafe { core::ptr::addr_of!((*heap).allocators).cast::<Allocator>() };
    let mut index = 0;
    while index < ALLOCATOR_COUNT {
        let registry = unsafe { core::ptr::addr_of!((*allocators.add(index)).registry) };
        let status = unsafe { dump_registry(registry, only_large, total, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

/// # Safety
///
/// The caller holds the heap lock and supplies live registries, allocators,
/// allocation state, and exception outputs. When non-null, stats points to
/// initialized totals.
/// A reclaim callback can add blocks, but must preserve existing block links.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_sweep_heap(
    heap: *mut HeapStorage,
    stats: *mut SweepStats,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let allocators = unsafe { core::ptr::addr_of_mut!((*heap).allocators).cast::<Allocator>() };
    let mut index = 0;
    while index < ALLOCATOR_COUNT {
        let allocator = unsafe { allocators.add(index) };
        let mut block = unsafe { (*allocator).registry.first };
        while !block.is_null() {
            let status = unsafe {
                sweep_block(
                    block,
                    allocator,
                    heap,
                    stats,
                    native_exception,
                    payload,
                )
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
            block = unsafe { (*block).next_registered };
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

unsafe fn sweep_block(
    block: *mut HeapBlock,
    allocator: *mut Allocator,
    heap: *mut HeapStorage,
    stats: *mut SweepStats,
    _native_exception: *mut c_void,
    _payload: *mut u64,
) -> Status {
    let slots = unsafe { core::ptr::addr_of_mut!((*block).slots) };
    let occupied = unsafe { core::ptr::addr_of_mut!((*slots).occupied).cast::<bool>() };
    let mut cells = OccupiedCells { block, next: 0 };
    while let Some((slot, cell)) = unsafe { cells.next() } {
        let (marks, mask) = unsafe { mark_word(block, slot) };
        let marked = unsafe { marks.read() } & mask != 0;
        let collectible = !marked && cell_collectible(cell);
        if collectible {
            // Hide this cell from scans while its destructor runs. A destructor
            // can allocate and consume the block's remaining free slots.
            unsafe {
                occupied.add(slot).write(false);
                nat_rust_drop_rust_cell(cell);
                finish_release_slot(slots, cell.cast(), slot);
                link_free_block(core::ptr::addr_of_mut!((*allocator).free_blocks), slots);
                (*heap).free_cells = (*heap).free_cells.wrapping_add(1);
            }
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.dead = stats.dead.wrapping_add(1);
            }
        } else {
            unsafe { marks.write(marks.read() & !mask) };
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.live = stats.live.wrapping_add(1);
            }
        }
    }
    Status::Ok
}

impl CellList {
    fn new() -> Self {
        Self {
            cells: core::ptr::null_mut(),
            length: 0,
            capacity: 0,
        }
    }

    fn push(&mut self, cell: *const c_void) -> bool {
        if self.length == self.capacity && !self.grow() {
            return false;
        }
        unsafe { self.cells.add(self.length).write(cell) };
        self.length = self.length.wrapping_add(1);
        true
    }

    fn grow(&mut self) -> bool {
        const MAX_CELLS: usize = isize::MAX as usize / size_of::<*const c_void>();

        if self.capacity == MAX_CELLS {
            return false;
        }
        let capacity = self.capacity.saturating_mul(2).max(64).min(MAX_CELLS);
        let bytes = capacity.wrapping_mul(size_of::<*const c_void>());
        // This storage belongs to the collector and never triggers a Ruby GC.
        let cells = unsafe { realloc(self.cells.cast(), bytes) }.cast::<*const c_void>();
        if cells.is_null() {
            return false;
        }
        self.cells = cells;
        self.capacity = capacity;
        true
    }

    fn pop(&mut self) -> Option<*const c_void> {
        if self.length == 0 {
            return None;
        }
        self.length = self.length.wrapping_sub(1);
        Some(unsafe { self.cells.add(self.length).read() })
    }
}

impl Drop for CellList {
    fn drop(&mut self) {
        unsafe { free(self.cells.cast()) };
    }
}

/// # Safety
///
/// The caller exclusively owns the worklist and the cell remains live until
/// marking completes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_push_mark_cell(
    stack: *mut c_void,
    cell: *const c_void,
) -> bool {
    let stack = unsafe { &mut *stack.cast::<MarkStack>() };
    if let Some((block, slot)) = unsafe { (&*stack.heap).find_slot(cell as usize) } {
        // The worker can finish constructing this slot after it resumes.
        // Keep the mark outside the native object's memory.
        let (marks, mask) = unsafe { mark_word(block, slot) };
        let word = unsafe { marks.read() };
        if word & mask != 0 {
            return true;
        }
        if !stack.pending.push(cell) {
            return false;
        }
        unsafe { marks.write(word | mask) };
        return true;
    }

    let mark = unsafe { stack_mark_bit(cell, stack.stack_mark_offset) };
    if unsafe { mark.read() } {
        return true;
    }
    if !stack.stack_cells.push(cell) || !stack.pending.push(cell) {
        return false;
    }
    unsafe { mark.write(true) };
    true
}

/// # Safety
///
/// The caller keeps the worklist, collection, and output slots live. The visitor
/// may enqueue more cells in this same worklist.
unsafe fn mark_cells(
    stack: *mut MarkStack,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut visitor = Visitor { worklist: stack };
    let visitor = core::ptr::addr_of_mut!(visitor).cast::<c_void>();
    loop {
        // Finish borrowing the worklist before visiting children, since the
        // callback can grow it.
        let Some(cell) = (unsafe { (&mut *stack).pending.pop() }) else {
            return Status::Ok;
        };
        let status =
            unsafe { trace_cell(cell, visitor, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
}

/// # Safety
///
/// The main thread holds the heap lock. The outcome slots stay live
/// throughout the cycle. Successful bridge callbacks leave the exception and
/// payload slots untouched.
unsafe fn run_gc_cycle(heap: *mut HeapStorage, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let stack_mark_offset = STACK_MARK_OFFSET;
    crate::thread_object::stop_the_world();

    let mut worklist = MarkStack {
        heap,
        pending: CellList::new(),
        stack_cells: CellList::new(),
        stack_mark_offset,
    };
    let stack = core::ptr::addr_of_mut!(worklist);
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    let mark_start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    let roots = unsafe { gather_roots(stack, native_exception, payload) };
    let mark = if matches!(roots, Status::Ok) {
        unsafe { mark_cells(stack, native_exception, payload) }
    } else {
        roots
    };
    if profiled {
        let mark_end = crate::native_profiler::nat_rust_profiler_now();
        unsafe { crate::native_profiler::nat_rust_profiler_push(crate::native_profiler::EventKind::Gc, c"GC_Mark".as_ptr(), mark_start, mark_end) };
    }
    while let Some(cell) = worklist.stack_cells.pop() {
        unsafe { stack_mark_bit(cell, stack_mark_offset).write(false) };
    }
    if !matches!(mark, Status::Ok) {
        unsafe { clear_heap_marks(heap) };
    }

    crate::thread_object::wake_up_the_world();
    if !matches!(mark, Status::Ok) {
        return mark;
    }

    let sweep = unsafe { sweep(heap, native_exception, payload) };
    if !matches!(sweep, Status::Ok) {
        unsafe { clear_heap_marks(heap) };
    }
    if profiled {
        let end = crate::native_profiler::nat_rust_profiler_now();
        unsafe { crate::native_profiler::nat_rust_profiler_push(crate::native_profiler::EventKind::Gc, c"GC_Collect".as_ptr(), mark_start, end) };
    }
    sweep
}

/// What tracing functions receive as their `visitor`: the mark worklist.
/// C++ `Cell::Visitor` has the same layout.
#[repr(C)]
pub(crate) struct Visitor {
    worklist: *mut MarkStack,
}

fn mark_cell(visitor: *mut c_void, cell: *const c_void) {
    extern "C" {
        fn abort() -> !;
    }
    if cell.is_null() {
        return;
    }
    let worklist = unsafe { (*visitor.cast::<Visitor>()).worklist };
    if !unsafe { nat_rust_push_mark_cell(worklist.cast(), cell) } {
        unsafe { crate::errors::write_stderr(b"[FATAL] out of memory while marking\n") };
        unsafe { abort() };
    }
}

/// Marks `child` reachable.
///
/// # Safety
///
/// `visitor` comes from the collector and `child` is null or a live cell.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_cell(visitor: *mut c_void, child: *const c_void, _native_exception: *mut c_void, _payload: *mut u64) -> Status {
    mark_cell(visitor, child);
    Status::Ok
}

/// Marks what `value` points to, if it is a heap object.
///
/// # Safety
///
/// `visitor` comes from the collector.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_value(visitor: *mut c_void, value: Value, _native_exception: *mut c_void, _payload: *mut u64) -> Status {
    let bits = value.to_bits();
    if bits != 0 && bits & 0b111 == 0 {
        mark_cell(visitor, bits as *const c_void);
    }
    Status::Ok
}

/// Marks the heap cells among `count` words copied from a stack or registers.
///
/// # Safety
///
/// `visitor` comes from the collector and `words` holds `count` words.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mark_words(visitor: *mut c_void, words: *const usize, count: usize) {
    const BATCH: usize = 64;
    let mut roots = [core::ptr::null_mut(); BATCH];
    let found = unsafe { nat_rust_find_roots(heap(), words, count.min(BATCH), roots.as_mut_ptr()) };
    let mut index = 0;
    while index < found {
        if let Some(&root) = roots.get(index) {
            mark_cell(visitor, root);
        }
        index = index.wrapping_add(1);
    }
}

extern "C" {
    fn nat_gc_scan_current_stack(visitor: *mut c_void, start_of_stack: *const c_void);
    fn nat_rust_thread_current_exception() -> *mut c_void;
}

// Marks the roots: the current stack and registers, the global environment,
// the exception being raised, every thread, and the symbol table.
unsafe fn gather_roots(stack: *mut MarkStack, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut visitor = Visitor { worklist: stack };
    let visitor = core::ptr::addr_of_mut!(visitor).cast::<c_void>();
    let current = crate::thread_object::current_thread_value();
    let start_of_stack = unsafe { (*crate::thread_object::thread_data(current)).start_of_stack };
    unsafe { nat_gc_scan_current_stack(visitor, start_of_stack) };
    mark_cell(visitor, unsafe { crate::global_env::nat_rust_global_env() });
    mark_cell(visitor, unsafe { nat_rust_thread_current_exception() });
    let threads = unsafe { &*crate::thread_object::nat_rust_thread_registry() };
    let mut index = 0;
    while let Some(thread) = threads.get(index) {
        unsafe { nat_rust_visit_value(visitor, thread, native_exception, payload) };
        index = index.wrapping_add(1);
    }
    let mut index = 0;
    while index < 3 {
        unsafe { nat_rust_visit_value(visitor, Value::from_bits(crate::boolean_methods::nat_rust_boolean_string(index)), native_exception, payload) };
        index = index.wrapping_add(1);
    }
    let _lock = GcLock::new();
    unsafe { crate::symbol_object::nat_rust_visit_symbols(visitor, native_exception, payload) }
}

// Whether an unmarked cell may be freed: symbols live forever, and a thread
// only once its native thread is gone.
fn cell_collectible(cell: *mut c_void) -> bool {
    if unsafe { cell.cast::<u8>().read() } != OBJECT_CELL {
        return true;
    }
    let object = Value::from_bits(cell as u64);
    match unsafe { crate::object::nat_rust_value_type(object) } {
        crate::object::SYMBOL => false,
        crate::object::THREAD => crate::thread_object::thread_collectible(object),
        _ => true,
    }
}

// Cells outside the managed heap (on a stack) keep a temporary mark in the
// byte after their kind (`Cell::m_stack_marked`).
const STACK_MARK_OFFSET: usize = 1;

static mut HEAP: *mut HeapStorage = core::ptr::null_mut();

// The heap, created on first use.
fn heap() -> *mut HeapStorage {
    extern "C" {
        fn abort() -> !;
    }
    let existing = unsafe { core::ptr::addr_of!(HEAP).read() };
    if !existing.is_null() {
        return existing;
    }
    let heap = nat_rust_create_heap_storage(core::mem::align_of::<u64>());
    if heap.is_null() {
        unsafe { abort() };
    }
    unsafe { core::ptr::addr_of_mut!(HEAP).write(heap) };
    heap
}

/// Allocates a zeroed cell of `size` bytes, collecting first when the heap
/// runs low. Returns null when memory runs out.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_allocate(size: usize) -> *mut u8 {
    extern "C" {
        fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
        fn abort() -> !;
    }
    let _lock = GcLock::new();
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    let start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    let heap = heap();
    let action = unsafe { nat_rust_prepare_heap_allocation(heap, size, false) };
    match action {
        AllocationAction::UnsupportedSize => {
            let message = b"[FATAL] no allocator for this cell size\n";
            unsafe { write(2, message.as_ptr().cast(), message.len()) };
            unsafe { abort() };
        }
        AllocationAction::OutOfMemory => return core::ptr::null_mut(),
        AllocationAction::None => {}
        AllocationAction::Collect | AllocationAction::CollectAndReset => {
            let mut native_exception = 0u64;
            let mut payload = 0;
            // A failed collection leaves the heap usable; allocation goes on.
            unsafe { collect(core::ptr::addr_of_mut!(native_exception).cast(), &mut payload) };
            if matches!(action, AllocationAction::CollectAndReset) {
                unsafe { nat_rust_finish_heap_allocation_check(heap) };
            }
        }
    }
    let cell = unsafe { nat_rust_take_heap_slot(heap, size) }.cast::<u8>();
    if !cell.is_null() {
        // A zeroed header is an object cell (CellKind::Object) with no stack
        // mark; the caller writes its own kind.
        unsafe { cell.cast::<u64>().write(0) };
    }
    if profiled {
        unsafe { crate::native_profiler::nat_rust_profiler_push(crate::native_profiler::EventKind::Allocate, c"Allocate".as_ptr(), start, crate::native_profiler::nat_rust_profiler_now()) };
    }
    cell
}

/// Runs a collection. Only the main thread collects for now; elsewhere this
/// does nothing.
///
/// # Safety
///
/// The outcome slots are writable.
pub(crate) unsafe fn collect(native_exception: *mut c_void, payload: *mut u64) -> Status {
    if !crate::thread_object::is_main_thread(crate::thread_object::current_thread_value()) {
        return Status::Ok;
    }
    let _lock = GcLock::new();
    unsafe { run_gc_cycle(heap(), native_exception, payload) }
}

unsafe fn sweep(heap: *mut HeapStorage, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    let start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    let status = unsafe { nat_rust_sweep_heap(heap, core::ptr::null_mut(), native_exception, payload) };
    if profiled {
        unsafe { crate::native_profiler::nat_rust_profiler_push(crate::native_profiler::EventKind::Gc, c"GC_Sweep".as_ptr(), start, crate::native_profiler::nat_rust_profiler_now()) };
    }
    status
}

/// Turns collection on or off, returning whether it was on.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_set_enabled(enabled: bool) -> bool {
    let _lock = GcLock::new();
    unsafe { nat_rust_set_gc_enabled(heap(), enabled) }
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_gc_enabled() -> bool {
    unsafe { nat_rust_gc_enabled(heap()) }
}

/// Prints every cell (or only the large ones) to stderr, then the count.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_dump(only_large: bool) {
    extern "C" {
        fn dprintf(fd: c_int, format: *const core::ffi::c_char, ...) -> c_int;
    }
    let _lock = GcLock::new();
    let mut total = 0i64;
    let mut native_exception = 0u64;
    let mut payload = 0;
    unsafe { nat_rust_dump_heap(heap(), only_large, &mut total, core::ptr::addr_of_mut!(native_exception).cast(), &mut payload) };
    unsafe { dprintf(2, c"Total allocations: %lld\n".as_ptr(), total) };
}

pub(crate) fn total_allocations() -> usize {
    let _lock = GcLock::new();
    unsafe { nat_rust_heap_used_cells(heap()) }
}

/// Destroys every cell at exit when the heap asks for it (for leak checks).
#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_release_at_exit() -> bool {
    let _lock = GcLock::new();
    let heap = heap();
    if !unsafe { nat_rust_collect_all_at_exit(heap) } {
        return false;
    }
    unsafe {
        nat_rust_drop_heap_storage(heap);
        core::ptr::addr_of_mut!(HEAP).write(core::ptr::null_mut());
    }
    true
}

/// Finds heap cells among `count` words copied from a stack or registers.
///
/// # Safety
///
/// `words` holds `count` words and `roots` has room for `count` pointers.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_heap_find_roots(words: *const usize, count: usize, roots: *mut *mut c_void) -> usize {
    unsafe { nat_rust_find_roots(heap(), words, count, roots) }
}

extern "C" {
    fn nat_rust_gc_lock();
    fn nat_rust_gc_unlock();
}

// Holds the collector's recursive lock until dropped, as native code does
// with `g_gc_recursive_mutex`.
pub(crate) struct GcLock;

impl GcLock {
    pub(crate) fn new() -> Self {
        unsafe { nat_rust_gc_lock() };
        GcLock
    }
}

impl Drop for GcLock {
    fn drop(&mut self) {
        unsafe { nat_rust_gc_unlock() };
    }
}

extern "C" {
    fn printf(format: *const core::ffi::c_char, ...) -> core::ffi::c_int;
}

crate::rust_method::rust_method!(nat_rust_gc_enable, |_, _, _, _, _, _| Ok(Value::from_bool(!nat_rust_heap_set_enabled(true))));
crate::rust_method::rust_method!(nat_rust_gc_disable, |_, _, _, _, _, _| Ok(Value::from_bool(!nat_rust_heap_set_enabled(false))));
crate::rust_method::rust_method!(nat_rust_gc_dump, |_, _, _, _, _, _| {
    nat_rust_heap_dump(false);
    Ok(Value::NIL)
});
crate::rust_method::rust_method!(nat_rust_gc_print_stats, |_, _, _, _, _, _| {
    unsafe { printf(c"allocations: %zu\n".as_ptr(), total_allocations()) };
    Ok(Value::from_bool(true))
});
crate::rust_method::rust_method!(nat_rust_gc_start_method, |env, _, args, _, _, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_gc_start(env, args.frame(), ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(Value::NIL)
});

// GC.start takes no positional arguments and only its documented keywords.
unsafe fn nat_rust_gc_validate_start(env: *mut c_void, args: *const c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut start = 0;
    let mut has_keywords = false;
    let count = unsafe { crate::args::nat_rust_argument_window(args, &mut start, &mut has_keywords) };
    let positional = count.wrapping_sub(usize::from(has_keywords));
    let status = unsafe { crate::args::nat_rust_check_argc(env, positional, 0, 0, core::ptr::null(), 0, native_exception, payload) };
    if !matches!(status, Status::Ok) || !has_keywords {
        return status;
    }
    let mut names = [core::ptr::null_mut(); 3];
    let words: [&core::ffi::CStr; 3] = [c"full_mark", c"immediate_mark", c"immediate_sweep"];
    let mut index = 0;
    while let (Some(slot), Some(word)) = (names.get_mut(index), words.get(index)) {
        match crate::value::intern_method_name(word, native_exception) {
            Ok(symbol) => *slot = symbol.to_bits() as *mut c_void,
            Err(error) => return unsafe { crate::write_outcome(Err(error), payload) },
        }
        index = index.wrapping_add(1);
    }
    let kwargs = unsafe { crate::args::nat_rust_argument_value(args, count.wrapping_sub(1)) };
    let names = crate::args::KeywordNames::optional(&names);
    unsafe { crate::args::nat_rust_check_keyword_args(env, kwargs, &names, 0, native_exception, payload) }
}

// CellKind values in gc/cell.hpp for the cells whose layout Rust owns. Their
// data follows the 8-byte cell header.
const OBJECT_CELL: u8 = 0;
const BACKTRACE_CELL: u8 = 1;
const BLOCK_CELL: u8 = 2;
const CONSTANT_CELL: u8 = 3;
const ENV_CELL: u8 = 4;
const GLOBAL_ENV_CELL: u8 = 5;
const GLOBAL_VARIABLE_INFO_CELL: u8 = 6;
const HASH_KEY_CELL: u8 = 7;
const LEXICAL_SCOPE_CELL: u8 = 8;
const LOCAL_VARIABLES_CELL: u8 = 9;
const METHOD_CELL: u8 = 10;
const THROW_CATCH_CELL: u8 = 11;
const CELL_DATA_OFFSET: usize = 8;

/// Marks everything a cell references.
///
/// # Safety
///
/// `cell` must be a live cell and the output slots writable.
unsafe fn trace_cell(cell: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    let data = cell.cast::<u8>().wrapping_add(CELL_DATA_OFFSET);
    match unsafe { cell.cast::<u8>().read() } {
        BACKTRACE_CELL => crate::Status::Ok,
        BLOCK_CELL => unsafe { crate::block::nat_rust_trace_block_references(data.cast(), visitor, native_exception, payload) },
        CONSTANT_CELL => unsafe { crate::constant::nat_rust_trace_constant(data.cast(), visitor, native_exception, payload) },
        GLOBAL_ENV_CELL => unsafe { crate::global_env::trace_global_env(cell, visitor, native_exception, payload) },
        GLOBAL_VARIABLE_INFO_CELL => unsafe { crate::global_variable_info::nat_rust_visit_global_data(data.cast(), visitor, native_exception, payload) },
        HASH_KEY_CELL => unsafe { crate::hash_object::nat_rust_hash_trace_entry(data.cast(), visitor, native_exception, payload) },
        LEXICAL_SCOPE_CELL => unsafe { crate::lexical_scope::nat_rust_trace_lexical_scope(data.cast(), visitor, native_exception, payload) },
        ENV_CELL => unsafe { crate::env::nat_rust_trace_env_references(data.cast(), visitor, native_exception, payload) },
        LOCAL_VARIABLES_CELL => unsafe { crate::array_storage::nat_rust_trace_array_storage(data.cast(), visitor, native_exception, payload) },
        METHOD_CELL => unsafe { crate::method::trace_method_cell(cell, visitor, native_exception, payload) },
        THROW_CATCH_CELL => unsafe { crate::throw_catch_exception::nat_rust_trace_throw_data(data.cast(), visitor, native_exception, payload) },
        OBJECT_CELL => unsafe { crate::object::trace_object_cell(cell, visitor, native_exception, payload) },
        _ => crate::Status::Ok,
    }
}

/// Releases what a cell owns, before its slot is freed.
///
/// # Safety
///
/// `cell` must be a cell that is being destroyed.
unsafe fn nat_rust_drop_rust_cell(cell: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(CELL_DATA_OFFSET);
    match unsafe { cell.cast::<u8>().read() } {
        BACKTRACE_CELL => unsafe { crate::backtrace::nat_rust_drop_backtrace(data.cast()) },
        BLOCK_CELL => unsafe { crate::block::nat_rust_drop_block_references(data.cast()) },
        CONSTANT_CELL => unsafe { crate::constant::nat_rust_drop_constant(data.cast()) },
        ENV_CELL | GLOBAL_VARIABLE_INFO_CELL | HASH_KEY_CELL => {}
        GLOBAL_ENV_CELL => unsafe { crate::global_env::drop_global_env(cell) },
        LEXICAL_SCOPE_CELL => unsafe { crate::lexical_scope::nat_rust_drop_lexical_scope(data.cast()) },
        LOCAL_VARIABLES_CELL => unsafe { crate::array_storage::nat_rust_array_storage_drop(data.cast()) },
        METHOD_CELL => unsafe { crate::method::drop_method_cell(cell) },
        THROW_CATCH_CELL => unsafe { crate::throw_catch_exception::nat_rust_drop_throw_data(data.cast()) },
        OBJECT_CELL => unsafe { crate::object::drop_object_cell(cell) },
        _ => {}
    }
}

// Prints one line describing a cell to stderr, for heap dumps.
unsafe fn describe_cell(cell: *mut c_void) {
    extern "C" {
        fn dprintf(fd: c_int, format: *const core::ffi::c_char, ...) -> c_int;
    }
    let name: &core::ffi::CStr = match unsafe { cell.cast::<u8>().read() } {
        BACKTRACE_CELL => c"Backtrace",
        BLOCK_CELL => c"Block",
        CONSTANT_CELL => c"Constant",
        ENV_CELL => c"Env",
        GLOBAL_ENV_CELL => c"GlobalEnv",
        GLOBAL_VARIABLE_INFO_CELL => c"GlobalVariableInfo",
        HASH_KEY_CELL => c"HashKey",
        LEXICAL_SCOPE_CELL => c"LexicalScope",
        LOCAL_VARIABLES_CELL => c"LocalVariables",
        METHOD_CELL => c"Method",
        THROW_CATCH_CELL => c"ThrowCatchException",
        _ => {
            let object = Value::from_bits(cell as u64);
            match unsafe { crate::object::nat_rust_value_type(object) } {
                crate::object::STRING => {
                    let bytes = unsafe { crate::string_object::string_bytes_address(cell) };
                    let length = unsafe { crate::string_object::string_length_at(cell) };
                    unsafe { dprintf(2, c"<StringObject %p string=\"%.*s\">\n".as_ptr(), cell, length.min(c_int::MAX as usize) as c_int, bytes) };
                    return;
                }
                crate::object::SYMBOL => {
                    let mut length = 0;
                    let bytes = unsafe { crate::symbol_object::nat_rust_symbol_bytes(cell, &mut length) };
                    unsafe { dprintf(2, c"<SymbolObject %p name=\"%.*s\">\n".as_ptr(), cell, length.min(c_int::MAX as usize) as c_int, bytes) };
                    return;
                }
                object_type => crate::object::type_name(object_type),
            }
        }
    };
    unsafe { dprintf(2, c"<%s %p>\n".as_ptr(), name.as_ptr(), cell) };
}
