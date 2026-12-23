use crate::{Status, Value};
use core::{
    ffi::{c_int, c_void},
    mem::size_of,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicU8, AtomicUsize, Ordering},
};

// The C++ visitor borrows an opaque handle during collection.
struct MarkStack {
    heap: *const HeapStorage,
    pending: CellList,
    stack_cells: CellList,
    stack_mark_offset: usize,
    parallel: bool,
}

struct CellList {
    cells: *mut *const c_void,
    length: usize,
    capacity: usize,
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
            registry: BlockRegistry { by_address: core::ptr::null_mut(), first: core::ptr::null_mut(), count: 0, capacity: 0 },
            free_blocks: core::ptr::null_mut(),
        }
    }

    // Keep a small reserve per size class, with extra headroom for large
    // live heaps so allocating after a sweep does not immediately grow them.
    fn trim_empty_blocks(&mut self, slot_budget: usize) -> usize {
        const MIN_EMPTY_RESERVE: usize = 10;
        if slot_budget == 0 || self.registry.count <= MIN_EMPTY_RESERVE {
            return 0;
        }

        let mut empty_blocks = 0usize;
        let mut slots = self.free_blocks;
        while let Some(block) = unsafe { slots.as_ref() } {
            empty_blocks = empty_blocks.wrapping_add(usize::from(block.free_count == block.total_count));
            slots = block.next_free_block;
        }
        let occupied_blocks = self.registry.count.wrapping_sub(empty_blocks);
        let reserve = MIN_EMPTY_RESERVE.max(occupied_blocks / 4);
        if empty_blocks <= reserve {
            return 0;
        }

        let mut keep = reserve;
        let mut released_slots = 0usize;
        let mut link = core::ptr::addr_of_mut!(self.free_blocks);
        while let Some(block) = unsafe { link.read().as_mut() } {
            if block.free_count == block.total_count {
                if keep == 0 {
                    if block.total_count > slot_budget.wrapping_sub(released_slots) {
                        break;
                    }
                    unsafe { link.write(block.next_free_block) };
                    block.on_free_list = false;
                    released_slots = released_slots.wrapping_add(block.total_count);
                    continue;
                }
                keep = keep.wrapping_sub(1);
            }
            link = core::ptr::addr_of_mut!(block.next_free_block);
        }

        // All empty blocks were on the free list after sweeping. An empty
        // block we just unlinked must also leave both registry indexes.
        if released_slots != 0 {
            self.registry.release_unlinked_empty_blocks();
        }
        released_slots
    }
}

// The intermediate sizes fit symbols and blocks (88), arrays (104),
// and hashes, environments and classes (184).
const SLOT_SIZES: [usize; 8] = [64, 88, 104, 128, 184, 256, 512, 1024];
const ALLOCATOR_COUNT: usize = SLOT_SIZES.len();
const SLOT_UNIT: usize = size_of::<u64>();
const SIZE_BUCKETS: usize = SLOT_SIZES[ALLOCATOR_COUNT - 1] / SLOT_UNIT + 1;

// Round requests up to a word, then select the smallest slot that fits.
// The shared allocator and the thread-local lists must agree on the index.
const SIZE_CLASSES: [u8; SIZE_BUCKETS] = {
    let mut classes = [0; SIZE_BUCKETS];
    let mut class = 0;
    let mut bucket = 0;
    while class < ALLOCATOR_COUNT {
        let size = SLOT_SIZES[class];
        assert!(size % SLOT_UNIT == 0 && bucket * SLOT_UNIT <= size);
        while bucket * SLOT_UNIT <= size {
            classes[bucket] = class as u8;
            bucket += 1;
        }
        class += 1;
    }
    classes
};

pub(crate) struct HeapStorage {
    allocators: [Allocator; ALLOCATOR_COUNT],
    mark_blocks: [AtomicPtr<HeapBlock>; MARK_BLOCK_CACHE_SIZE],
    mark_workers: [MarkWorker; 2],
    previous_live: usize,
    mark_pending: CellList,
    mark_stack_cells: CellList,
    cell_alignment: usize,
    free_cells: usize,
    total_cells: usize,
    allocations_since_check: usize,
    next_gc_cells: usize,
    previous_reclaimed: usize,
    collecting: bool,
    lowest_address: usize,
    highest_address: usize,
    gc_enabled: AtomicBool,
    collect_all_at_exit: AtomicBool,
}

pub(crate) fn nat_rust_create_heap_storage(cell_alignment: usize) -> *mut HeapStorage {
    let heap = unsafe { malloc(size_of::<HeapStorage>()) }.cast::<HeapStorage>();
    if !heap.is_null() {
        unsafe {
            heap.write(HeapStorage {
                allocators: SLOT_SIZES.map(Allocator::new),
                mark_blocks: [const { AtomicPtr::new(core::ptr::null_mut()) }; MARK_BLOCK_CACHE_SIZE],
                mark_workers: core::array::from_fn(|_| MarkWorker::new(heap)),
                previous_live: 0,
                mark_pending: CellList::new(),
                mark_stack_cells: CellList::new(),
                cell_alignment,
                free_cells: 0,
                total_cells: 0,
                allocations_since_check: 0,
                next_gc_cells: 0,
                previous_reclaimed: 0,
                collecting: false,
                lowest_address: usize::MAX,
                highest_address: 0,
                gc_enabled: AtomicBool::new(false),
                collect_all_at_exit: AtomicBool::new(false),
            });
        }
    }
    heap
}

/// # Safety
///
/// The heap stays live throughout the read.
pub(crate) unsafe fn nat_rust_gc_enabled(heap: *const HeapStorage) -> bool {
    unsafe { (*heap).gc_enabled.load(core::sync::atomic::Ordering::Relaxed) }
}

/// # Safety
///
/// The heap stays live throughout the exchange.
pub(crate) unsafe fn nat_rust_set_gc_enabled(heap: *mut HeapStorage, enabled: bool) -> bool {
    unsafe { (*heap).gc_enabled.swap(enabled, Ordering::Relaxed) }
}

/// # Safety
///
/// The heap stays live throughout the read.
pub(crate) unsafe fn nat_rust_collect_all_at_exit(heap: *const HeapStorage) -> bool {
    unsafe { (*heap).collect_all_at_exit.load(core::sync::atomic::Ordering::Relaxed) }
}

#[repr(u8)]
enum AllocationAction {
    None,
    Collect { lazy: bool },
    UnsupportedSize,
    OutOfMemory,
}

fn heap_size_class(size: usize) -> usize {
    SIZE_CLASSES.get(size.div_ceil(SLOT_UNIT)).map_or(usize::MAX, |&class| class as usize)
}

/// The caller keeps the heap live under the heap lock. Returns null for a
/// size outside the configured allocation classes.
///
/// # Safety
///
/// `heap` points to live, initialized HeapStorage, and the caller holds the
/// heap lock.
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
unsafe fn prepare_heap_allocation(heap: *mut HeapStorage, size: usize) -> AllocationAction {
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
    if unsafe { (*heap).collecting } || !unsafe { nat_rust_gc_enabled(heap) } {
        return AllocationAction::None;
    }
    // Backing storage can grow even if every refill comes from a pool.
    // Sweep eagerly under that pressure to release large buffers promptly.
    if backing_pressure() {
        return AllocationAction::Collect { lazy: false };
    }
    let previous_count = unsafe { (*heap).allocations_since_check };
    unsafe { (*heap).allocations_since_check = previous_count.wrapping_add(1) };
    if previous_count < CHECK_INTERVAL {
        return AllocationAction::None;
    }
    let free = unsafe { (*heap).free_cells }.saturating_add(PENDING_SLOTS.load(Ordering::Relaxed));
    let cells = unsafe { (*heap).total_cells.saturating_sub(free) };
    let free_percent = unsafe { free.wrapping_mul(100).checked_div((*heap).total_cells) };
    let cell_pressure = cells >= unsafe { (*heap).next_gc_cells } && free_percent.is_some_and(|percent| percent < MIN_FREE_PERCENT);
    if cell_pressure {
        return AllocationAction::Collect { lazy: true };
    }
    unsafe { (*heap).allocations_since_check = 0 };
    AllocationAction::None
}

const BACKING_GROWTH_MINIMUM: usize = 64 * 1024 * 1024;
static BACKING_LIMIT: AtomicUsize = AtomicUsize::new(BACKING_GROWTH_MINIMUM);

fn backing_pressure() -> bool {
    unsafe { nat_rust_live_backing_bytes() >= BACKING_LIMIT.load(Ordering::Relaxed) }
}

const MAX_RESERVE: usize = 128 * 1024;
const HEAP_BLOCK_SIZE: usize = 32 * 1024;
// Index 64 MiB of contiguous blocks before wrapping. Keep these 16 KiB
// on the heap so a collection on a small fiber stack is safe.
const MARK_BLOCK_CACHE_SIZE: usize = 2048;
const MAX_BLOCK_SLOTS: usize = HEAP_BLOCK_SIZE / SLOT_SIZES[0];
const BITMAP_WORDS: usize = MAX_BLOCK_SLOTS.div_ceil(64);

#[repr(C)]
struct FreeSlot {
    // Keep the index in the unused bytes of CellHeader. A free list can
    // then become a thread's reservation list without rewriting each cell.
    kind: AtomicU8,
    padding: [u8; 5],
    index: u16,
    next: *mut FreeSlot,
}

const _: () = assert!(MAX_BLOCK_SLOTS <= u16::MAX as usize);
const _: () = assert!(core::mem::offset_of!(FreeSlot, next) == CELL_DATA_OFFSET);

#[derive(Clone, Copy, Default)]
struct SlotBitmap([u64; BITMAP_WORDS]);

#[derive(Default)]
struct MarkBitmap([AtomicU64; BITMAP_WORDS]);

impl MarkBitmap {
    fn contains(&self, slot: usize) -> bool {
        self.0[slot >> 6].load(Ordering::Relaxed) & 1u64.rotate_left(slot as u32) != 0
    }

    // The work belongs to exactly one stack. An edge to an already
    // marked object needs no write, including highly shared class pointers.
    // Worker startup and completion synchronize the contents of each phase.
    fn claim(&self, slot: usize, parallel: bool) -> bool {
        let word = &self.0[slot >> 6];
        let mask = 1u64.rotate_left(slot as u32);
        let old = word.load(Ordering::Relaxed);
        if old & mask != 0 {
            return false;
        }
        if parallel {
            return word.fetch_or(mask, Ordering::Relaxed) & mask == 0;
        }
        word.store(old | mask, Ordering::Relaxed);
        true
    }
}

impl SlotBitmap {
    fn contains(&self, slot: usize) -> bool {
        self.0[slot >> 6] & 1u64.rotate_left(slot as u32) != 0
    }

    fn remove(&mut self, slot: usize) {
        self.0[slot >> 6] &= !1u64.rotate_left(slot as u32);
    }

    fn insert(&mut self, slot: usize) {
        self.0[slot >> 6] |= 1u64.rotate_left(slot as u32);
    }

    fn fill(&mut self, count: usize) {
        let full = count / 64;
        self.0[..full].fill(u64::MAX);
        if count % 64 != 0 {
            self.0[full] = (1u64 << (count % 64)) - 1;
        }
    }
}

struct OccupiedCells {
    block: *mut HeapBlock,
    next: usize,
}

impl OccupiedCells {
    /// # Safety
    ///
    /// The block stays allocated while this cursor is in use.
    unsafe fn next(&mut self) -> Option<(usize, *mut c_void)> {
        // A destructor may change occupancy between calls to next.
        let slots = unsafe { &(*self.block).slots };
        while self.next < slots.total_count {
            let slot = self.next;
            self.next = slot.wrapping_add(1);
            if slots.occupied.contains(slot) {
                let cell = unsafe { HeapBlock::memory(self.block).add(slot.wrapping_mul(slots.cell_size)) };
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
    // Set under the heap lock when any slot may need collector-only
    // cleanup. Keep it set until the last occupant dies.
    serial: bool,
    occupied: SlotBitmap,
    marks: MarkBitmap,
}

#[repr(C)]
struct HeapBlock {
    slots: BlockSlots,
    next_registered: *mut HeapBlock,
    next_batch: *mut HeapBlock,
    memory_offset: usize,
}

impl HeapBlock {
    /// # Safety
    ///
    /// `block` points to a live, initialized heap block.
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

    fn release_unlinked_empty_blocks(&mut self) {
        let released = |block: &HeapBlock| block.slots.total_count == block.slots.free_count && !block.slots.on_free_list;

        let mut link = core::ptr::addr_of_mut!(self.first);
        while let Some(block) = unsafe { link.read().as_mut() } {
            if released(block) {
                unsafe { link.write(block.next_registered) };
            } else {
                link = core::ptr::addr_of_mut!(block.next_registered);
            }
        }

        // Compact the address index in one pass and preserve its sort order.
        let mut kept = 0usize;
        for index in 0..self.count {
            let block = unsafe { self.by_address.add(index).read() };
            if released(unsafe { &*block }) {
                unsafe { free(block.cast()) };
            } else {
                unsafe { self.by_address.add(kept).write(block) };
                kept = kept.wrapping_add(1);
            }
        }
        self.count = kept;
    }
}

fn memory_offset(cell_alignment: usize) -> usize {
    let alignment = cell_alignment.max(core::mem::align_of::<FreeSlot>());
    let mask = alignment.wrapping_sub(1);
    size_of::<HeapBlock>().wrapping_add(mask) & !mask
}

/// # Safety
///
/// The caller holds the heap lock and has completed sweeping its live heap.
unsafe fn trim_empty_heap_blocks(heap: *mut HeapStorage, headroom: usize) {
    const TRIM_FREE_PERCENT: usize = 65;

    let heap = unsafe { &mut *heap };
    let free_percent = heap.free_cells.saturating_mul(100).checked_div(heap.total_cells).unwrap_or(0);
    if free_percent < TRIM_FREE_PERCENT {
        return;
    }

    // Retain the next cycle's allocation budget. Releasing those blocks
    // here would force every high-turnover cycle to map them again.
    let slot_budget = heap.free_cells.saturating_sub(headroom);
    let mut remaining_budget = slot_budget;
    let mut lowest = usize::MAX;
    let mut highest = 0usize;
    for allocator in &mut heap.allocators {
        remaining_budget = remaining_budget.wrapping_sub(allocator.trim_empty_blocks(remaining_budget));
        let registry = &allocator.registry;
        if registry.count != 0 {
            let first = unsafe { registry.by_address.read() } as usize;
            let last = unsafe { registry.by_address.add(registry.count.wrapping_sub(1)).read() } as usize;
            lowest = lowest.min(first);
            highest = highest.max(last.wrapping_add(HEAP_BLOCK_SIZE));
        }
    }
    let released = slot_budget.wrapping_sub(remaining_budget);
    heap.free_cells = heap.free_cells.wrapping_sub(released);
    heap.total_cells = heap.total_cells.wrapping_sub(released);
    heap.lowest_address = lowest;
    heap.highest_address = highest;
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
        core::ptr::addr_of_mut!((*block).next_batch).write(core::ptr::null_mut());
        core::ptr::addr_of_mut!((*block).memory_offset).write(offset);
        core::ptr::addr_of_mut!((*block).next_registered).write(registry.first);
        let slots = core::ptr::addr_of_mut!((*block).slots);
        init_block_slots(slots, block.cast::<u8>().add(offset), cell_size, total_count);
        link_free_block(free_blocks, slots);
    }
    let index = registry.lower_bound(block as usize);
    let following = registry.count.wrapping_sub(index);
    let insertion = unsafe { registry.by_address.add(index) };
    unsafe {
        memmove(insertion.add(1).cast(), insertion.cast(), following.wrapping_mul(size_of::<*mut c_void>()));
        insertion.write(block);
    }
    // Prepending leaves a sweep already walking the chain undisturbed.
    registry.first = block;
    registry.count = registry.count.wrapping_add(1);
    block
}

/// # Safety
///
/// `heap` is the live, initialized heap that owns `allocator`, and the caller
/// holds the heap lock.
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

impl FreeSlot {
    /// # Safety
    /// The cell is unused and large enough for a free list node.
    unsafe fn write(cell: *mut u8, index: usize, next: *mut Self) -> *mut Self {
        let node = cell.cast::<Self>();
        unsafe { node.write(Self { kind: AtomicU8::new(RESERVED_CELL), padding: [0; 5], index: index as u16, next }) };
        node
    }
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
        self.occupied.insert(free.index as usize);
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

    /// # Safety
    ///
    /// The address must be an empty slot able to hold a FreeSlot.
    /// `index` is that slot's index in this block.
    unsafe fn link_free_slot(&mut self, cell: *mut u8, index: usize) {
        self.free_list = unsafe { FreeSlot::write(cell, index, self.free_list) };
    }
}

/// # Safety
///
/// The caller provides unused storage for the block header and its cell area.
/// The cell count fits the occupancy map and the stride fits and aligns a
/// FreeSlot. The initialized block stays at a fixed address.
unsafe fn init_block_slots(slots: *mut BlockSlots, memory: *mut u8, cell_size: usize, total_count: usize) {
    unsafe {
        slots.write(BlockSlots {
            next_free_block: core::ptr::null_mut(),
            free_list: core::ptr::null_mut(),
            cell_size,
            total_count,
            free_count: total_count,
            on_free_list: false,
            serial: false,
            occupied: SlotBitmap::default(),
            marks: MarkBitmap::default(),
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
/// slots. The caller clears and initializes the cell before releasing the lock.
unsafe fn nat_rust_take_heap_slot(heap: *mut HeapStorage, size: usize, can_sweep_locally: bool) -> *mut c_void {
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
    slots.serial |= !can_sweep_locally;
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

/// # Safety
///
/// The caller hid the slot from scans and destroyed its native cell.
/// `slots` points to the live slots of the block that holds `cell` at slot
/// `index`.
unsafe fn finish_release_slot(slots: *mut BlockSlots, cell: *mut u8, index: usize) {
    let slots = unsafe { &mut *slots };
    unsafe {
        slots.link_free_slot(cell, index);
    }
    slots.free_count = slots.free_count.wrapping_add(1);
}

impl MarkStack {
    fn find_root(&mut self, word: usize) -> Option<*mut c_void> {
        let (block, slot) = self.find_slot(word)?;
        let slots = unsafe { &(*block).slots };
        if slots.occupied.contains(slot) {
            let memory = unsafe { HeapBlock::memory(block) };
            return Some(unsafe { memory.add(slot.wrapping_mul(slots.cell_size)).cast() });
        }
        None
    }

    fn find_slot(&mut self, word: usize) -> Option<(*mut HeapBlock, usize)> {
        let heap = unsafe { &*self.heap };
        if word == 0 || word & 0b111 != 0 || word < heap.lowest_address || word >= heap.highest_address {
            return None;
        }
        let address = word & !HEAP_BLOCK_SIZE.wrapping_sub(1);
        let cache_index = (address / HEAP_BLOCK_SIZE) & (MARK_BLOCK_CACHE_SIZE - 1);
        let mut block = heap.mark_blocks[cache_index].load(Ordering::Relaxed);
        if block as usize != address {
            block = heap.allocators.iter().map(|allocator| allocator.registry.find(address)).find(|block| !block.is_null())?;
            // Registered blocks stay live throughout marking. Keep only hits
            // so unrelated stack words do not evict known heap blocks.
            heap.mark_blocks[cache_index].store(block, Ordering::Relaxed);
        }
        let slots = unsafe { &(*block).slots };
        let memory = unsafe { HeapBlock::memory(block) };
        let slot = slots.index_of(memory, word)?;
        Some((block, slot))
    }
}

/// # Safety
///
/// The caller owns the mark stack and holds the heap lock.
/// The input contains count initialized words and the
/// output has room for up to count cell pointers.
unsafe fn find_roots(stack: &mut MarkStack, words: *const usize, count: usize, roots: *mut *mut c_void) -> usize {
    let mut index = 0;
    let mut found = 0usize;
    while index < count {
        let word = unsafe { words.add(index).read() };
        if let Some(root) = stack.find_root(word) {
            unsafe { roots.add(found).write(root) };
            found = found.wrapping_add(1);
        }
        index = index.wrapping_add(1);
    }
    found
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn nat_rust_live_backing_bytes() -> usize;
    fn aligned_alloc(alignment: usize, size: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, size: usize) -> *mut c_void;
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn nat_gc_prepare_marker() -> bool;
    fn nat_gc_stop_marker();
    fn nat_gc_parallel_mark(context: *mut c_void);
    fn nat_gc_map_mark_storage(size: usize) -> *mut c_void;
    fn nat_gc_unmap_mark_storage(address: *mut c_void, size: usize);
}

pub(crate) fn nat_rust_gc_start(env: crate::env::EnvRef, args: &crate::args::NativeArgs, payload: &mut u64) -> Status {
    let status = nat_rust_gc_validate_start(env, args, payload);
    if !matches!(status, Status::Ok) {
        return status;
    }
    // All supported keyword combinations run the same synchronous collector.
    collect(false);
    Status::Ok
}

/// Non-heap cells use their temporary C++ mark bit while workers are paused.
///
/// # Safety
///
/// `cell` is a live non-heap cell with its mark flag at byte offset
/// `mark_offset`.
unsafe fn stack_mark_bit(cell: *const c_void, mark_offset: usize) -> *mut bool {
    unsafe { cell.cast::<u8>().add(mark_offset).cast_mut().cast() }
}

/// # Safety
///
/// The caller holds the heap lock and destroys this registry exactly once.
unsafe fn drop_block_registry(registry: *mut BlockRegistry) {
    let mut block = unsafe { (*registry).first };
    while !block.is_null() {
        let next = unsafe { (*block).next_registered };
        let mut cells = OccupiedCells { block, next: 0 };
        while let Some((slot, cell)) = unsafe { cells.next() } {
            unsafe {
                (*block).slots.occupied.remove(slot);
                nat_rust_drop_cell(cell);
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
pub(crate) unsafe fn nat_rust_drop_heap_storage(heap: *mut HeapStorage) {
    let allocators = unsafe { core::ptr::addr_of_mut!((*heap).allocators).cast::<Allocator>() };
    let mut index = 0;
    while index < ALLOCATOR_COUNT {
        let allocator = unsafe { allocators.add(index) };
        unsafe { drop_block_registry(core::ptr::addr_of_mut!((*allocator).registry)) };
        index = index.wrapping_add(1);
    }
    unsafe {
        heap.drop_in_place();
        free(heap.cast());
    }
}

/// # Safety
///
/// The registry and all registered blocks stay live during the count.
unsafe fn registry_used_cells(registry: *const BlockRegistry) -> usize {
    let mut block = unsafe { (*registry).first };
    let mut total = 0usize;
    while !block.is_null() {
        let mut cells = OccupiedCells { block, next: 0 };
        while let Some((_, cell)) = unsafe { cells.next() } {
            if unsafe { (*cell.cast::<AtomicU8>()).load(Ordering::Acquire) } != RESERVED_CELL {
                total = total.wrapping_add(1);
            }
        }
        block = unsafe { (*block).next_registered };
    }
    total
}

/// # Safety
///
/// The heap and all registered blocks stay live during the count.
pub(crate) unsafe fn nat_rust_heap_used_cells(heap: *const HeapStorage) -> usize {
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
unsafe fn dump_registry(registry: *const BlockRegistry, only_large: bool, total: &mut i64, payload: &mut u64) -> Status {
    let mut block = unsafe { (*registry).first };
    while !block.is_null() {
        let mut cells = OccupiedCells { block, next: 0 };
        while let Some((_, cell)) = unsafe { cells.next() } {
            if unsafe { (*cell.cast::<AtomicU8>()).load(Ordering::Acquire) } == RESERVED_CELL {
                continue;
            }
            let _ = (only_large, &payload);
            unsafe { describe_cell(cell) };
            {
                *total = (*total).wrapping_add(1)
            };
        }
        block = unsafe { (*block).next_registered };
    }
    Status::Ok
}

/// # Safety
///
/// The heap and its cells stay live during inspection. Output slots stay
/// writable across the native callbacks.
pub(crate) unsafe fn nat_rust_dump_heap(heap: *const HeapStorage, only_large: bool, total: &mut i64, payload: &mut u64) -> Status {
    let allocators = unsafe { core::ptr::addr_of!((*heap).allocators).cast::<Allocator>() };
    let mut index = 0;
    while index < ALLOCATOR_COUNT {
        let registry = unsafe { core::ptr::addr_of!((*allocators.add(index)).registry) };
        let status = unsafe { dump_registry(registry, only_large, total, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

/// # Safety
///
/// The caller holds the heap lock and marking has just finished. A
/// destructor may prepend blocks, but cannot change existing links.
unsafe fn sweep(heap: *mut HeapStorage, mut batches: Option<&mut Batches>) {
    let allocators = unsafe { core::ptr::addr_of_mut!((*heap).allocators).cast::<Allocator>() };
    for index in 0..ALLOCATOR_COUNT {
        let allocator = unsafe { allocators.add(index) };
        let mut block = unsafe { (*allocator).registry.first };
        while !block.is_null() {
            if !batches.as_mut().is_some_and(|b| unsafe { b.defer(index, block) }) {
                unsafe { sweep_block(block, allocator, heap) };
            }
            block = unsafe { (*block).next_registered };
        }
    }
}

/// # Safety
/// The caller owns the block's sweep. Snapshot the candidates before
/// invoking destructors, which can allocate from this block. New cells
/// must survive this pass.
unsafe fn each_unmarked(block: *mut HeapBlock, mut visit: impl FnMut(usize, *mut u8)) {
    let slots = unsafe { core::ptr::addr_of_mut!((*block).slots) };
    let (occupied, marked, stride) = unsafe { ((*slots).occupied, core::mem::take(&mut (*slots).marks), (*slots).cell_size) };
    let memory = unsafe { HeapBlock::memory(block) };
    for (word, bits) in occupied.0.iter().enumerate() {
        let mut dead = bits & !marked.0[word].load(Ordering::Relaxed);
        while dead != 0 {
            let slot = word.wrapping_mul(64).wrapping_add(dead.trailing_zeros() as usize);
            dead &= dead.wrapping_sub(1);
            visit(slot, unsafe { memory.add(slot.wrapping_mul(stride)) });
        }
    }
}

/// # Safety
/// The cell is dead and exclusively owned by the sweeper.
unsafe fn drop_payload(cell: *mut u8) {
    if unsafe { cell.read() != OBJECT_CELL || crate::object::needs_cleanup(cell.cast()) } {
        unsafe { nat_rust_drop_cell(cell.cast()) };
    }
}

/// # Safety
/// The caller holds the heap lock and owns this block in the given allocator.
unsafe fn sweep_block(block: *mut HeapBlock, allocator: *mut Allocator, heap: *mut HeapStorage) -> usize {
    let slots = unsafe { core::ptr::addr_of_mut!((*block).slots) };
    let mut reclaimed = 0usize;
    unsafe {
        each_unmarked(block, |slot, cell| {
            if !cell_collectible(cell.cast()) {
                return;
            }
            (*slots).occupied.remove(slot);
            drop_payload(cell);
            finish_release_slot(slots, cell, slot);
            link_free_block(core::ptr::addr_of_mut!((*allocator).free_blocks), slots);
            (*heap).free_cells = (*heap).free_cells.wrapping_add(1);
            reclaimed = reclaimed.wrapping_add(1);
        });
        if (*slots).free_count == (*slots).total_count {
            (*slots).serial = false;
        }
    }
    reclaimed
}

impl CellList {
    fn new() -> Self {
        Self { cells: core::ptr::null_mut(), length: 0, capacity: 0 }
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
        // Suspended threads can hold libc's allocator locks.
        let cells = unsafe { nat_gc_map_mark_storage(bytes) }.cast::<*const c_void>();
        if cells.is_null() {
            return false;
        }
        if self.length != 0 {
            unsafe { memmove(cells.cast(), self.cells.cast(), self.length.wrapping_mul(size_of::<*const c_void>())) };
        }
        *self = Self { cells, length: self.length, capacity };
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
        if !self.cells.is_null() {
            unsafe { nat_gc_unmap_mark_storage(self.cells.cast(), self.capacity.wrapping_mul(size_of::<*const c_void>())) };
        }
    }
}

/// # Safety
///
/// The caller exclusively owns the worklist and the cell remains live until
/// marking completes.
pub(crate) unsafe fn nat_rust_push_mark_cell(stack: *mut c_void, cell: *const c_void) -> bool {
    let stack = unsafe { &mut *stack.cast::<MarkStack>() };
    if let Some((block, slot)) = stack.find_slot(cell as usize) {
        // The worker can finish constructing this slot after it resumes.
        // Keep the mark outside the native object's memory.
        let marks = unsafe { &(*block).slots.marks };
        return !marks.claim(slot, stack.parallel) || stack.pending.push(cell);
    }

    if stack.parallel {
        return stack.stack_cells.push(cell);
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
unsafe fn mark_cells(stack: *mut MarkStack) {
    let mut visitor = Visitor { worklist: stack };
    let visitor = core::ptr::addr_of_mut!(visitor).cast::<c_void>();
    loop {
        // Finish borrowing the worklist before visiting children, since the
        // callback can grow it.
        let Some(cell) = (unsafe { (&mut *stack).pending.pop() }) else {
            return;
        };
        unsafe { trace_cell(cell, visitor) };
    }
}

// Take an immutable range of roots once per batch and traverse the
// reachable graph using a private stack.
struct MarkJob {
    next: AtomicUsize,
    roots: *const *const c_void,
    length: usize,
    workers: *mut MarkWorker,
}

struct MarkWorker {
    stack: MarkStack,
    serial: CellList,
}

impl MarkWorker {
    fn new(heap: *const HeapStorage) -> Self {
        Self {
            stack: MarkStack {
                heap,
                pending: CellList::new(),
                stack_cells: CellList::new(),
                stack_mark_offset: STACK_MARK_OFFSET,
                parallel: true,
            },
            serial: CellList::new(),
        }
    }
}

/// # Safety
/// The world is stopped and the worker owns this cell's mark. Only trace
/// payloads that read stable storage without invoking callbacks or locking.
unsafe fn parallel_traceable(cell: *const c_void) -> bool {
    use crate::object::{ARRAY, CLASS, HASH, MODULE, OBJECT, STRING, SYMBOL};
    match unsafe { cell.cast::<u8>().read() } {
        OBJECT_CELL => {
            matches!(crate::object::type_of(Value::from_bits(cell as u64)), ARRAY | CLASS | HASH | MODULE | OBJECT | STRING | SYMBOL)
        }
        ENV_CELL | BLOCK_CELL | METHOD_CELL | CONSTANT_CELL | HASH_KEY_CELL | LEXICAL_SCOPE_CELL | GLOBAL_VARIABLE_INFO_CELL => true,
        _ => false,
    }
}

/// # Safety
/// The caller gives each worker a distinct index and waits for all of them
/// to return before inspecting the stacks or continuing the collection.
#[no_mangle]
unsafe extern "C" fn nat_rust_mark_worker(context: *mut c_void, index: usize) {
    let job = unsafe { &*context.cast::<MarkJob>() };
    let worker = unsafe { &mut *job.workers.add(index) };
    loop {
        let start = job.next.fetch_add(64, Ordering::Relaxed);
        if start >= job.length {
            break;
        }
        for n in start..start.saturating_add(64).min(job.length) {
            if !worker.stack.pending.push(unsafe { job.roots.add(n).read() }) {
                crate::abort();
            }
        }
        while let Some(cell) = worker.stack.pending.pop() {
            let mut visitor = Visitor { worklist: core::ptr::addr_of_mut!(worker.stack) };
            if unsafe { parallel_traceable(cell) } {
                unsafe { trace_cell(cell, core::ptr::addr_of_mut!(visitor).cast()) };
            } else if !worker.serial.push(cell) {
                crate::abort();
            }
        }
    }
}

/// # Safety
/// The collector owns the heap and the root worklist and all other Ruby
/// threads are suspended.
unsafe fn parallel_mark(stack: *mut MarkStack) {
    let heap = unsafe { (*stack).heap.cast_mut() };
    // Move the worker stacks out while the heap is shared for lookup.
    let mut workers = unsafe { core::mem::replace(&mut (*heap).mark_workers, core::array::from_fn(|_| MarkWorker::new(heap))) };
    let mut job = MarkJob {
        next: AtomicUsize::new(0),
        roots: unsafe { (*stack).pending.cells },
        length: unsafe { (*stack).pending.length },
        workers: workers.as_mut_ptr(),
    };
    unsafe { nat_gc_parallel_mark(core::ptr::addr_of_mut!(job).cast()) };
    unsafe { (*stack).pending.length = 0 };
    let mut visitor = Visitor { worklist: stack };
    for worker in &mut workers {
        // Non-heap cells carry their mark in the stack frame. Only the
        // collector may examine or modify these marks.
        while let Some(cell) = worker.stack.stack_cells.pop() {
            unsafe { mark_cell(core::ptr::addr_of_mut!(visitor).cast(), cell) };
        }
        while let Some(cell) = worker.serial.pop() {
            if !unsafe { (*stack).pending.push(cell) } {
                crate::abort();
            }
        }
    }
    unsafe { (*heap).mark_workers = workers };
    unsafe { mark_cells(stack) };
}

/// # Safety
/// The collecting thread holds the heap lock throughout the cycle.
unsafe fn run_gc_cycle(heap: *mut HeapStorage, lazy: bool) {
    unsafe { finish_sweeping(heap) };
    unsafe { (*heap).collecting = true };
    // Entries are valid for one mark phase only. Blocks may be released
    // by the preceding sweep and their addresses reused outside the heap.
    for block in unsafe { &(*heap).mark_blocks } {
        block.store(core::ptr::null_mut(), Ordering::Relaxed);
    }
    let stack_mark_offset = STACK_MARK_OFFSET;
    let mut worklist = MarkStack {
        heap,
        pending: unsafe { core::mem::replace(&mut (*heap).mark_pending, CellList::new()) },
        stack_cells: unsafe { core::mem::replace(&mut (*heap).mark_stack_cells, CellList::new()) },
        stack_mark_offset,
        parallel: false,
    };
    let stack = core::ptr::addr_of_mut!(worklist);
    // For a small live set a hand-off costs more than tracing it serially.
    const MIN_PARALLEL_LIVE: usize = 16 * 1024;
    let parallel = unsafe { (*heap).previous_live >= MIN_PARALLEL_LIVE && nat_gc_prepare_marker() };
    crate::thread_object::stop_the_world();
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    let mark_start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    unsafe { gather_roots(stack, parallel) };
    if parallel {
        unsafe { parallel_mark(stack) }
    } else {
        unsafe { mark_cells(stack) }
    };
    // Remove weak references before sweep can reuse their slots.
    let mut marked = |value: Value| {
        worklist.find_slot(value.to_bits() as usize).is_some_and(|(block, slot)| unsafe { (*block).slots.marks.contains(slot) })
    };
    crate::string_object::retain_interned_strings(&mut marked);
    crate::class_object::retain_live_subclasses(&mut marked);
    crate::finalizer::enqueue(&mut marked);
    crate::weak_map::retain_live(marked);
    let mark_end = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    while let Some(cell) = worklist.stack_cells.pop() {
        unsafe { stack_mark_bit(cell, stack_mark_offset).write(false) };
    }

    crate::thread_object::wake_up_the_world();
    worklist.pending.length = 0;
    unsafe {
        (*heap).mark_pending = worklist.pending;
        (*heap).mark_stack_cells = worklist.stack_cells;
    }
    if profiled {
        crate::native_profiler::record_event(crate::native_profiler::EventKind::Gc, b"GC_Mark", mark_start, mark_end);
    }
    let free_before = unsafe { (*heap).free_cells };
    let mut batches = Batches { heads: [core::ptr::null_mut(); LOCAL_CLASSES], count: 0 };
    let sweep_start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    unsafe { sweep(heap, (lazy && !profiled).then_some(&mut batches)) };
    if profiled {
        crate::native_profiler::record_event(
            crate::native_profiler::EventKind::Gc,
            b"GC_Sweep",
            sweep_start,
            crate::native_profiler::nat_rust_profiler_now(),
        );
    }
    // A full collection traces every survivor. When a workload
    // repeatedly frees most of its allocations, amortize that scan
    // over a larger batch. Limit the extra space for large heaps.
    let available = unsafe { (*heap).free_cells }.saturating_add(batches.count);
    let live = unsafe { (*heap).total_cells.saturating_sub(available) };
    let freed = available.saturating_sub(free_before);
    let base = live.div_ceil(4).max(live.min(64 * 1024));
    let growth = base.max(freed.saturating_mul(2).min(live.saturating_mul(3)).min(MAX_RESERVE));
    // A size class can exhaust its blocks while other classes still have
    // free slots. Retain enough for demand seen on two consecutive sweeps,
    // including the unused slots, without raising the collection threshold.
    let repeated = freed.min(unsafe { (*heap).previous_reclaimed });
    let reserve = repeated.saturating_add(free_before.min(repeated)).min(MAX_RESERVE);
    unsafe {
        (*heap).previous_reclaimed = freed;
        (*heap).previous_live = live;
        trim_empty_heap_blocks(heap, growth.max(reserve).saturating_sub(batches.count));
        (*heap).next_gc_cells = live.saturating_add(growth);
    }
    let baseline = unsafe { nat_rust_live_backing_bytes() };
    BACKING_LIMIT.store(baseline.saturating_add((baseline / 4).max(BACKING_GROWTH_MINIMUM)), Ordering::Relaxed);
    batches.publish();
    if profiled {
        let end = crate::native_profiler::nat_rust_profiler_now();
        crate::native_profiler::record_event(crate::native_profiler::EventKind::Gc, b"GC_Collect", mark_start, end);
    }
    unsafe {
        (*heap).allocations_since_check = 0;
        (*heap).collecting = false;
    }
}

/// What tracing functions receive as their `visitor`: the mark worklist.
/// C++ `Cell::Visitor` has the same layout.
#[repr(C)]
pub(crate) struct Visitor {
    worklist: *mut MarkStack,
}

/// # Safety
///
/// `visitor` comes from the collector and `cell` is null or a live cell.
unsafe fn mark_cell(visitor: *mut c_void, cell: *const c_void) {
    if cell.is_null() {
        return;
    }
    let worklist = unsafe { (*visitor.cast::<Visitor>()).worklist };
    if !unsafe { nat_rust_push_mark_cell(worklist.cast(), cell) } {
        crate::errors::write_stderr(b"[FATAL] out of memory while marking\n");
        crate::abort();
    }
}

/// Marks `child` reachable.
///
/// # Safety
///
/// `visitor` comes from the collector and `child` is null or a live cell.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_cell(visitor: *mut c_void, child: *const c_void) {
    unsafe { mark_cell(visitor, child) };
}

/// Marks what `value` points to, if it is a heap object.
///
/// # Safety
///
/// `visitor` comes from the collector.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_value(visitor: *mut c_void, value: Value) {
    let bits = value.to_bits();
    if bits != 0 && bits & 0b111 == 0 {
        unsafe { mark_cell(visitor, bits as *const c_void) };
    }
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
    let stack = unsafe { &mut *(*visitor.cast::<Visitor>()).worklist };
    let found = unsafe { find_roots(stack, words, count.min(BATCH), roots.as_mut_ptr()) };
    let mut index = 0;
    while index < found {
        if let Some(&root) = roots.get(index) {
            unsafe { mark_cell(visitor, root) };
        }
        index = index.wrapping_add(1);
    }
}

extern "C" {
    fn nat_gc_scan_current_stack(visitor: *mut c_void, start_of_stack: *const c_void);
    fn nat_rust_thread_current_exception() -> *mut c_void;
}

/// Marks the roots: the current stack and registers, the global environment,
/// the exception being raised, every thread, and the symbol table.
///
/// # Safety
///
/// `stack` points to a live MarkStack, and the caller is the thread
/// holding the heap lock with the other threads stopped.
unsafe fn gather_roots(stack: *mut MarkStack, parallel: bool) {
    let mut visitor = Visitor { worklist: stack };
    let visitor = core::ptr::addr_of_mut!(visitor).cast::<c_void>();
    let current = crate::thread_object::current_thread_value();
    let start_of_stack = crate::thread_object::thread_data(current).start_of_stack();
    unsafe { mark_cell(visitor, crate::global_env::nat_rust_global_env()) };
    // Expand the global environment on the collector so both workers can
    // claim its literals and classes as independent roots.
    if parallel {
        let global = unsafe { (*stack).pending.pop() };
        if let Some(cell) = global {
            unsafe { trace_cell(cell, visitor) };
        }
    }
    unsafe { nat_gc_scan_current_stack(visitor, start_of_stack) };
    crate::finalizer::visit(|value| unsafe { nat_rust_visit_value(visitor, value) });
    unsafe { mark_cell(visitor, nat_rust_thread_current_exception()) };
    crate::thread_object::THREAD_LIST.with_ref(|threads| {
        let mut index = 0;
        while let Some(thread) = threads.get(index) {
            unsafe { nat_rust_visit_value(visitor, thread) };
            index = index.wrapping_add(1);
        }
    });
    let mut index = 0;
    while index < 3 {
        unsafe { nat_rust_visit_value(visitor, Value::from_bits(crate::boolean_methods::nat_rust_boolean_string(index))) };
        index = index.wrapping_add(1);
    }
    let _lock = GcLock::new();
    unsafe { crate::symbol_object::nat_rust_visit_symbols(visitor) };
    unsafe { crate::c_extension::trace_roots(visitor) };
    unsafe { crate::signal_module::trace_roots(visitor) };
}

// Whether an unmarked cell may be freed: symbols live forever, and a thread
// only once its native thread is gone.
/// # Safety
///
/// `cell` is an allocated cell.
unsafe fn cell_collectible(cell: *mut c_void) -> bool {
    if unsafe { cell.cast::<u8>().read() } != OBJECT_CELL {
        return true;
    }
    let object = Value::from_bits(cell as u64);
    match crate::object::type_of(object) {
        crate::object::SYMBOL => false,
        crate::object::THREAD => crate::thread_object::thread_collectible(object),
        _ => true,
    }
}

#[repr(C)]
pub(crate) struct CellHeader {
    kind: u8,
    stack_marked: u8,
    reserved: [u8; 6],
}

const _: () = assert!(core::mem::size_of::<CellHeader>() == 8);
const _: () = assert!(core::mem::offset_of!(CellHeader, kind) == 0);
const _: () = assert!(core::mem::offset_of!(CellHeader, stack_marked) == 1);

/// A cell layout whose header carries `KIND`.
///
/// # Safety
///
/// `T` is `#[repr(C)]`, starts with a `CellHeader`, and every cell with kind
/// `KIND` has this layout.
pub unsafe trait CellType {
    const KIND: u8;
}

/// A live GC cell of type `T`. It holds an untyped pointer so that, across
/// FFI, it is just an address; `as_ptr` restores the type.
#[repr(transparent)]
pub struct CellRef<T: CellType>(core::ptr::NonNull<u8>, core::marker::PhantomData<*mut T>);

impl<T: CellType> Clone for CellRef<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: CellType> Copy for CellRef<T> {}

impl<T: CellType> PartialEq for CellRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<T: CellType> CellRef<T> {
    /// A newly allocated cell whose header the caller has written.
    ///
    /// # Safety
    ///
    /// `cell` is a live, non-null cell of kind `T::KIND`.
    pub(crate) unsafe fn new_unchecked(cell: *mut c_void) -> Self {
        Self(unsafe { core::ptr::NonNull::new_unchecked(cell.cast()) }, core::marker::PhantomData)
    }

    pub(crate) fn as_ptr(self) -> *mut T {
        self.0.as_ptr().cast()
    }

    pub(crate) fn as_void(self) -> *mut c_void {
        self.0.as_ptr().cast()
    }
}

/// The cell's address, or null for None.
pub(crate) fn cell_ptr<T: CellType>(cell: Option<CellRef<T>>) -> *mut c_void {
    cell.map_or(core::ptr::null_mut(), CellRef::as_void)
}

// Cells outside the managed heap keep a temporary mark in their header.
const STACK_MARK_OFFSET: usize = core::mem::offset_of!(CellHeader, stack_marked);

static HEAP: core::sync::atomic::AtomicPtr<HeapStorage> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[no_mangle]
extern "C" fn rb_during_gc() -> core::ffi::c_int {
    let _lock = GcLock::new();
    let heap = HEAP.load(core::sync::atomic::Ordering::Acquire);
    core::ffi::c_int::from(!heap.is_null() && unsafe { (*heap).collecting })
}

// The heap, created on first use.
fn heap() -> *mut HeapStorage {
    let existing = HEAP.load(core::sync::atomic::Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let heap = nat_rust_create_heap_storage(core::mem::align_of::<u64>());
    if heap.is_null() {
        crate::abort();
    }
    HEAP.store(heap, core::sync::atomic::Ordering::Release);
    heap
}

// Reserve small object slots in batches. Only the owner consumes them.
// A reservation is occupied but has no Ruby references or destructor. It
// stays invisible to heap dumps until the complete object is published.
// Before marking, revoke every thread's lists so sweep can reclaim unused
// slots (including those left behind by terminated threads).
const RESERVED_CELL: u8 = 255;
const LOCAL_CLASSES: usize = SIZE_CLASSES[256 / SLOT_UNIT] as usize + 1;
const _: () = assert!(LOCAL_CLASSES <= u8::BITS as usize);

// Between collections each size class is a pop-only list of full blocks.
// The collector alone publishes lists, after stop_the_world has excluded
// all readers from the preceding cycle. Even a losing CAS can therefore
// read next_batch without a lock or an ABA tag.
static POOLS: [AtomicPtr<HeapBlock>; LOCAL_CLASSES] = [const { AtomicPtr::new(core::ptr::null_mut()) }; LOCAL_CLASSES];
// Queued and in-flight slots stay occupied until claimed or drained.
// The last release lets heap inspection observe completed destruction.
static PENDING_SLOTS: AtomicUsize = AtomicUsize::new(0);

struct Batches {
    heads: [*mut HeapBlock; LOCAL_CLASSES],
    count: usize,
}

impl Batches {
    /// # Safety
    /// The collector owns this block and has finished marking. Full
    /// blocks are detached from free_blocks and their occupancy stays
    /// unchanged when a worker reserves the batch.
    unsafe fn defer(&mut self, class: usize, block: *mut HeapBlock) -> bool {
        let slots = unsafe { &(*block).slots };
        if class >= LOCAL_CLASSES || slots.free_count != 0 || slots.serial {
            return false;
        }
        let live = slots.marks.0.iter().map(|word| word.load(Ordering::Relaxed).count_ones() as usize).sum::<usize>();
        let dead = slots.total_count.wrapping_sub(live);
        // Avoid tiny refills and let trimming reclaim burst capacity
        // beyond the normal heap reserve.
        if dead < slots.total_count / 4 || dead > MAX_RESERVE.saturating_sub(self.count) {
            return false;
        }
        unsafe { (*block).next_batch = self.heads[class] };
        self.heads[class] = block;
        self.count = self.count.wrapping_add(dead);
        true
    }

    fn publish(self) {
        PENDING_SLOTS.store(self.count, Ordering::Relaxed);
        for (pool, head) in POOLS.iter().zip(self.heads) {
            pool.store(head, Ordering::Release);
        }
    }
}

// The caller holds local access. stop_the_world waits for the entire
// operation, including destruction of the old payloads, before marking.
fn claim_batch(class: usize) -> *mut FreeSlot {
    if backing_pressure() {
        return core::ptr::null_mut();
    }
    let pool = &POOLS[class];
    let mut block = pool.load(Ordering::Acquire);
    while !block.is_null() {
        let next = unsafe { (*block).next_batch };
        match pool.compare_exchange_weak(block, next, Ordering::Acquire, Ordering::Acquire) {
            Ok(_) => return unsafe { sweep_local(block) },
            Err(head) => block = head,
        }
    }
    core::ptr::null_mut()
}

/// # Safety
/// The caller owns this full block until the next collection. Only cells
/// whose destructors cannot acquire runtime locks may be present.
unsafe fn sweep_local(block: *mut HeapBlock) -> *mut FreeSlot {
    let mut count = 0usize;
    let mut first = core::ptr::null_mut();
    unsafe {
        each_unmarked(block, |slot, cell| {
            drop_payload(cell);
            first = FreeSlot::write(cell, slot, first);
            count = count.wrapping_add(1);
        });
    }
    PENDING_SLOTS.fetch_sub(count, Ordering::Release);
    first
}

/// # Safety
/// The caller holds the GC lock. Return unused batches to the ordinary
/// allocator before another mark phase or heap inspection.
unsafe fn finish_sweeping(heap: *mut HeapStorage) {
    for (index, pool) in POOLS.iter().enumerate() {
        let mut block = pool.swap(core::ptr::null_mut(), Ordering::Acquire);
        let allocator = unsafe { core::ptr::addr_of_mut!((*heap).allocators[index]) };
        while !block.is_null() {
            let reclaimed = unsafe { sweep_block(block, allocator, heap) };
            PENDING_SLOTS.fetch_sub(reclaimed, Ordering::Release);
            block = unsafe { (*block).next_batch };
        }
    }
    // Workers already sweeping cannot take runtime locks or call Ruby.
    while PENDING_SLOTS.load(Ordering::Acquire) != 0 {
        crate::sys::sched_yield();
    }
}

pub(crate) struct LocalAllocations {
    // Separate small reservations keep a single mutex or native wrapper
    // from forcing collector-only cleanup for a whole block of arrays.
    heads: [AtomicPtr<FreeSlot>; LOCAL_CLASSES],
    serial: [AtomicPtr<FreeSlot>; LOCAL_CLASSES],
    warmed: AtomicU8,
}

impl LocalAllocations {
    pub(crate) const fn new() -> Self {
        Self {
            heads: [const { AtomicPtr::new(core::ptr::null_mut()) }; LOCAL_CLASSES],
            serial: [const { AtomicPtr::new(core::ptr::null_mut()) }; LOCAL_CLASSES],
            warmed: AtomicU8::new(0),
        }
    }

    pub(crate) fn revoke(&self) {
        for head in self.heads.iter().chain(&self.serial) {
            head.store(core::ptr::null_mut(), Ordering::Relaxed);
        }
    }
}

/// Initialize a new object without exposing a partial payload to the collector.
/// The initializer must only write the new cell. It cannot call Ruby, take
/// locks or trigger collection. A miss releases the local guard before refill.
pub(crate) fn allocate_initialized<T>(size: usize, object_type: c_int, init: impl FnOnce(*mut u8) -> T) -> crate::RubyResult<T> {
    use crate::object::{ARRAY, COMPLEX, EXCEPTION, FLOAT, HASH, METHOD, OBJECT, PROC, RANGE, RATIONAL, STRING};
    // Opt in only types whose cleanup is limited to their own storage.
    // In particular, IO, threads, symbols and extension data stay serial.
    let can_sweep_locally =
        matches!(object_type, ARRAY | COMPLEX | EXCEPTION | METHOD | FLOAT | HASH | OBJECT | PROC | RANGE | RATIONAL | STRING);
    match try_initialize(size, OBJECT_CELL, can_sweep_locally, None, init) {
        Some(result) => Ok(result),
        None => crate::errors::raise_no_memory(),
    }
}

/// Construct a non-object cell from thread-local storage. The initializer
/// must write the payload only and cannot allocate Ruby objects or take locks.
pub(crate) fn allocate_cell<T: CellType>(init: impl FnOnce(*mut T)) -> CellRef<T> {
    try_allocate_cell(None, init).unwrap_or_else(|| crate::abort())
}

/// With an active storage borrow we can consume an already reserved cell,
/// but never refill the thread's list or trigger a collection.
pub(crate) fn try_allocate_cell<T: CellType>(borrow: Option<&StorageBorrow<'_>>, init: impl FnOnce(*mut T)) -> Option<CellRef<T>> {
    let can_sweep_locally =
        matches!(T::KIND, ENV_CELL | LOCAL_VARIABLES_CELL | HASH_KEY_CELL | BLOCK_CELL | THROW_CATCH_CELL | BACKTRACE_CELL);
    let cell = try_initialize(size_of::<T>(), T::KIND, can_sweep_locally, borrow, |cell| {
        init(cell.cast());
        cell
    })?;
    Some(unsafe { CellRef::new_unchecked(cell.cast()) })
}

fn try_initialize<T>(
    size: usize,
    kind: u8,
    can_sweep_locally: bool,
    borrow: Option<&StorageBorrow<'_>>,
    init: impl FnOnce(*mut u8) -> T,
) -> Option<T> {
    use crate::thread_object::{current_thread_value, thread_data, try_local};
    let current = current_thread_value();
    let thread = (current.to_bits() != 0).then(|| thread_data(current));
    let class = heap_size_class(size);
    let head = thread.as_ref().and_then(|t| {
        let heads = if can_sweep_locally { &t.allocations.heads } else { &t.allocations.serial };
        heads.get(class)
    });
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    if let (Some(thread), Some(head), false) = (thread, head, profiled) {
        // A storage borrow already holds the current thread's local guard.
        let local = if borrow.is_none() { try_local(thread) } else { None };
        if borrow.is_some() || local.is_some() {
            let mut slot = head.load(Ordering::Relaxed);
            if slot.is_null()
                && can_sweep_locally
                && borrow.is_none()
                && thread.allocations.warmed.load(Ordering::Relaxed) & (1 << class) != 0
            {
                slot = claim_batch(class);
            }
            if !slot.is_null() {
                // Only the owner can unlink this slot.
                head.store(unsafe { (*slot).next }, Ordering::Relaxed);
                // Clear only the requested payload, leaving the reservation
                // tag in place until initialization is complete.
                unsafe { slot.cast::<u8>().add(CELL_DATA_OFFSET).write_bytes(0, size - CELL_DATA_OFFSET) };
                let result = init(slot.cast());
                unsafe { (*slot).kind.store(kind, Ordering::Release) };
                return Some(result);
            }
        }
    }

    if borrow.is_some() {
        return None;
    }
    let _lock = GcLock::new();
    let cell = allocate_slow(size, can_sweep_locally);
    if cell.is_null() {
        return None;
    }
    let result = init(cell);
    unsafe { cell.write(kind) };
    let heap = heap();
    if let (Some(thread), Some(head)) = (thread, head) {
        if !profiled && !unsafe { (*heap).collecting } && head.load(Ordering::Relaxed).is_null() {
            let bit = 1 << class;
            let warm = can_sweep_locally && thread.allocations.warmed.fetch_or(bit, Ordering::Relaxed) & bit != 0;
            unsafe { refill(heap, size, head, warm, can_sweep_locally) };
        }
    }
    Some(result)
}

/// # Safety
/// The caller holds the heap lock outside collection and supplies an empty
/// list for a valid small size class.
unsafe fn refill(heap: *mut HeapStorage, size: usize, head: &AtomicPtr<FreeSlot>, warm: bool, can_sweep_locally: bool) {
    let allocator = unsafe { &mut *allocator_for(heap, size) };
    let Some(slots) = (unsafe { allocator.free_blocks.as_mut() }) else {
        return;
    };
    slots.serial |= !can_sweep_locally;
    let first = slots.free_list;
    let mut count = slots.free_count;
    // Short-lived threads often need only a handful of objects. Give them
    // the original small batch before dedicating a whole block per class.
    const STARTER: usize = 16 - 1; // The allocation that triggered refill used one slot.
    if !warm && count > STARTER {
        count = STARTER;
        let mut last = first;
        for _ in 0..count {
            last = slots.take_free_slot().cast();
        }
        unsafe { (*last).next = core::ptr::null_mut() };
    } else {
        // The free slots already carry the reserved tag. Detach the entire
        // chain and charge it once while the GC lock excludes other refills.
        allocator.free_blocks = slots.next_free_block;
        slots.next_free_block = core::ptr::null_mut();
        slots.on_free_list = false;
        slots.free_count = 0;
        slots.free_list = core::ptr::null_mut();
        slots.occupied.fill(slots.total_count);
    }
    unsafe {
        (*heap).free_cells = (*heap).free_cells.wrapping_sub(count);
        (*heap).allocations_since_check = (*heap).allocations_since_check.saturating_add(count);
    }
    head.store(first, Ordering::Relaxed);
}

/// Allocates a zeroed cell of `size` bytes, collecting first when the heap
/// runs low. Returns null when memory runs out.
pub(crate) fn nat_rust_heap_allocate(size: usize) -> *mut u8 {
    allocate_slow(size, false)
}

fn allocate_slow(size: usize, can_sweep_locally: bool) -> *mut u8 {
    let _lock = GcLock::new();
    let profiled = crate::native_profiler::nat_rust_profiler_enabled();
    let start = if profiled { crate::native_profiler::nat_rust_profiler_now() } else { 0 };
    let heap = heap();
    let action = unsafe { prepare_heap_allocation(heap, size) };
    match action {
        AllocationAction::UnsupportedSize => {
            let message = b"[FATAL] no allocator for this cell size\n";
            crate::sys::write_bytes(2, message);
            crate::abort();
        }
        AllocationAction::OutOfMemory => return core::ptr::null_mut(),
        AllocationAction::None => {}
        AllocationAction::Collect { lazy } => collect(lazy),
    }
    let cell = unsafe { nat_rust_take_heap_slot(heap, size, can_sweep_locally) }.cast::<u8>();
    if !cell.is_null() {
        // A zeroed header is an object cell (CellKind::Object) with no stack
        // mark; the caller writes its own kind.
        unsafe { cell.write_bytes(0, size) };
    }
    if profiled {
        crate::native_profiler::record_event(
            crate::native_profiler::EventKind::Allocate,
            b"Allocate",
            start,
            crate::native_profiler::nat_rust_profiler_now(),
        );
    }
    cell
}

/// Any registered Ruby thread can collect, serialized by the heap lock.
/// Explicit requests complete all cleanup before returning.
fn collect(lazy: bool) {
    if crate::thread_object::current_thread_value().to_bits() == 0 {
        return;
    }
    let _lock = GcLock::new();
    let heap = heap();
    if !unsafe { (*heap).collecting } {
        unsafe { run_gc_cycle(heap, lazy) };
    }
}

/// Turns collection on or off, returning whether it was on.
pub(crate) fn nat_rust_heap_set_enabled(enabled: bool) -> bool {
    let _lock = GcLock::new();
    unsafe { nat_rust_set_gc_enabled(heap(), enabled) }
}

/// Prints every cell (or only the large ones) to stderr, then the count.
pub(crate) fn nat_rust_heap_dump(only_large: bool) {
    extern "C" {
        fn dprintf(fd: c_int, format: *const core::ffi::c_char, ...) -> c_int;
    }
    let _lock = GcLock::new();
    let mut total = 0i64;
    let mut payload = 0;
    unsafe { finish_sweeping(heap()) };
    unsafe { nat_rust_dump_heap(heap(), only_large, &mut total, &mut payload) };
    unsafe { dprintf(2, c"Total allocations: %lld\n".as_ptr(), total) };
}

pub(crate) fn total_allocations() -> usize {
    let _lock = GcLock::new();
    unsafe { finish_sweeping(heap()) };
    unsafe { nat_rust_heap_used_cells(heap()) }
}

/// Destroys every cell at exit when the heap asks for it (for leak checks).
pub(crate) fn nat_rust_heap_release_at_exit() -> bool {
    let _lock = GcLock::new();
    let heap = heap();
    unsafe { nat_gc_stop_marker() };
    if !unsafe { nat_rust_collect_all_at_exit(heap) } {
        return false;
    }
    unsafe {
        finish_sweeping(heap);
        nat_rust_drop_heap_storage(heap);
        HEAP.store(core::ptr::null_mut(), core::sync::atomic::Ordering::Release);
    }
    true
}

extern "C" {
    fn nat_rust_gc_lock();
    pub(crate) fn nat_rust_gc_lock_held() -> c_int;
    fn nat_rust_gc_unlock();
}

// Holds the collector's recursive lock until dropped, as native code does
// with `g_gc_recursive_mutex`.
pub(crate) struct GcLock;

/// Short, non-nesting operations can borrow one or two buffers independently.
/// A compound operation or native pointer exposure can permanently move
/// this buffer to the recursive GC lock. No path waits for another
/// lock while holding a local borrow.
pub(crate) struct StorageLock(AtomicU8);

impl StorageLock {
    const BUSY: u8 = 1;
    const SHARED: u8 = 2;
    const SCOPED: u8 = 4;

    pub(crate) const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    pub(crate) fn share(&self, _lock: &GcLock) {
        if self.0.load(Ordering::Relaxed) == Self::SHARED {
            return;
        }
        if self.0.fetch_or(Self::SHARED, Ordering::Acquire) & Self::BUSY != 0 {
            while self.0.load(Ordering::Acquire) & Self::BUSY != 0 {
                crate::sys::sched_yield();
            }
        }
    }

    // The outermost compound operation excludes local borrows until
    // it returns. Recursive calls already hold the collector lock.
    pub(crate) fn scoped(&self, owner: Value) -> SharedStorage<'_> {
        let lock = GcLock::new();
        let first = self.0.load(Ordering::Relaxed) & (Self::SHARED | Self::SCOPED) == 0;
        if first && self.0.fetch_or(Self::SCOPED, Ordering::Acquire) & Self::BUSY != 0 {
            while self.0.load(Ordering::Acquire) & Self::BUSY != 0 {
                crate::sys::sched_yield();
            }
        }
        SharedStorage { _lock: lock, access: self, first, owner }
    }

    fn try_borrow(&self) -> Option<BufferBorrow<'_>> {
        self.0.compare_exchange(0, Self::BUSY, Ordering::Acquire, Ordering::Relaxed).ok().map(|_| BufferBorrow(&self.0))
    }

    // No Ruby calls, collection, callbacks or nested locking in operation.
    pub(crate) fn with<R>(&self, operation: impl FnOnce() -> R) -> R {
        self.with_pair(self, operation)
    }

    pub(crate) fn try_local(&self) -> Option<StorageBorrow<'_>> {
        use crate::thread_object::{current_thread_value, thread_data, try_local};
        if self.0.load(Ordering::Relaxed) != 0 || unsafe { nat_rust_gc_lock_held() } != 0 {
            return None;
        }
        let thread = current_thread_value();
        if thread.to_bits() == 0 {
            return None;
        }
        let local = try_local(thread_data(thread))?;
        Some(StorageBorrow { _buffer: self.try_borrow()?, _local: local })
    }

    // Never wait for a second buffer. If either is busy, release both and
    // the thread's local guard before trying the collector lock.
    pub(crate) fn with_pair<R>(&self, other: &Self, operation: impl FnOnce() -> R) -> R {
        self.borrow_pair(other, false, operation)
    }

    // Use for self-contained operations that never expose pointers and do
    // not need exclusion to extend to the end of an enclosing GC lock.
    pub(crate) fn with_leaf<R>(&self, operation: impl FnOnce() -> R) -> R {
        self.with_leaf_pair(self, operation)
    }

    pub(crate) fn with_leaf_pair<R>(&self, other: &Self, operation: impl FnOnce() -> R) -> R {
        self.borrow_pair(other, true, operation)
    }

    fn borrow_pair<R>(&self, other: &Self, leaf: bool, operation: impl FnOnce() -> R) -> R {
        if let Some(_first) = self.try_local() {
            if core::ptr::eq(self, other) {
                return operation();
            }
            if let Some(_second) = other.try_borrow() {
                return operation();
            }
        }
        if !leaf && unsafe { nat_rust_gc_lock_held() } != 0 {
            // A caller may be composing several operations atomically.
            let lock = GcLock::new();
            self.share(&lock);
            other.share(&lock);
            return operation();
        }
        // A standalone collision should not permanently promote both
        // participants. These leaf operations cannot collect.
        let _first = self.scoped(Value::NIL);
        let _second = other.scoped(Value::NIL);
        operation()
    }
}

pub(crate) struct SharedStorage<'a> {
    _lock: GcLock,
    access: &'a StorageLock,
    first: bool,
    owner: Value,
}

impl Drop for SharedStorage<'_> {
    fn drop(&mut self) {
        if self.first {
            self.access.0.fetch_and(!StorageLock::SCOPED, Ordering::Release);
        }
        // The collector needs the original cell, not just an interior pointer.
        core::hint::black_box(self.owner);
    }
}

// Release the storage before making this thread suspendible.
pub(crate) struct StorageBorrow<'a> {
    _buffer: BufferBorrow<'a>,
    _local: crate::thread_object::LocalGuard,
}

struct BufferBorrow<'a>(&'a AtomicU8);

impl Drop for BufferBorrow<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!StorageLock::BUSY, Ordering::Release);
    }
}

/// Process-wide data guarded by the GC lock.
pub(crate) struct GcCell<T>(core::cell::UnsafeCell<T>);

// Every access goes through `with`, which holds the GC lock.
unsafe impl<T> Sync for GcCell<T> {}

impl<T> GcCell<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self(core::cell::UnsafeCell::new(value))
    }

    /// Lends the value under the GC lock. The lock is recursive, so `use_value`
    /// must not reach this cell again: no allocating on the Ruby heap (which
    /// can collect) and no Ruby code.
    pub(crate) fn with<R>(&self, use_value: impl FnOnce(&mut T) -> R) -> R {
        let _lock = GcLock::new();
        use_value(unsafe { &mut *self.0.get() })
    }

    /// Lends the value for reading under the GC lock. Readers may nest, as
    /// when an allocation inside one triggers a collection that reads too;
    /// they must not call `with` on this cell.
    pub(crate) fn with_ref<R>(&self, use_value: impl FnOnce(&T) -> R) -> R {
        let _lock = GcLock::new();
        use_value(unsafe { &*self.0.get() })
    }
}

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

crate::rust_method::rust_method!(nat_rust_gc_enable, |_, _, _, _, _| Ok(Value::from_bool(!nat_rust_heap_set_enabled(true))));
crate::rust_method::rust_method!(nat_rust_gc_disable, |_, _, _, _, _| Ok(Value::from_bool(!nat_rust_heap_set_enabled(false))));
crate::rust_method::rust_method!(nat_rust_gc_dump, |_, _, _, _, _| {
    nat_rust_heap_dump(false);
    Ok(Value::NIL)
});
crate::rust_call::rust_call!(nat_rust_gc_live_slots, |_, _, _| {
    crate::integer_methods::box_integer_magnitude(total_allocations() as u64, false)
});
crate::rust_method::rust_method!(nat_rust_gc_print_stats, |_, _, _, _, _| {
    unsafe { printf(c"allocations: %zu\n".as_ptr(), total_allocations()) };
    Ok(Value::from_bool(true))
});
crate::rust_method::rust_method!(nat_rust_gc_start_method, |env, _, args, _, _| {
    let mut detail = 0;
    let status = args.with_native(|frame| nat_rust_gc_start(env, frame, &mut detail));
    crate::read_outcome(status, detail)?;
    crate::finalizer::checkpoint(env);
    Ok(Value::NIL)
});

/// GC.start takes no positional arguments and only its documented keywords.
fn nat_rust_gc_validate_start(env: crate::env::EnvRef, args: &crate::args::NativeArgs, payload: &mut u64) -> Status {
    let (_, count, has_keywords) = args.window();
    let positional = count.wrapping_sub(usize::from(has_keywords));
    let status = crate::write_outcome(crate::args::check_positional_argc(env, positional, 0, 0).map(|_| 0), payload);
    if !matches!(status, Status::Ok) || !has_keywords {
        return status;
    }
    let mut names = [Value::NIL; 3];
    let words: [&core::ffi::CStr; 3] = [c"full_mark", c"immediate_mark", c"immediate_sweep"];
    let mut index = 0;
    while let (Some(slot), Some(word)) = (names.get_mut(index), words.get(index)) {
        match crate::value::intern_method_name(word) {
            Ok(symbol) => *slot = symbol,
            Err(error) => return crate::write_outcome(Err(error), payload),
        }
        index = index.wrapping_add(1);
    }
    let kwargs = args.value(count.wrapping_sub(1));
    crate::write_outcome(crate::args::check_keyword_args(env, kwargs, &[], &names, 0), payload)
}

// Cell kinds whose data follows the cell header.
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
const CELL_DATA_OFFSET: usize = core::mem::size_of::<CellHeader>();

/// Marks everything a cell references.
///
/// # Safety
///
/// `cell` must be a live cell and the output slots writable.
unsafe fn trace_cell(cell: *const c_void, visitor: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(CELL_DATA_OFFSET);
    match unsafe { cell.cast::<u8>().read() } {
        BACKTRACE_CELL => {}
        BLOCK_CELL => unsafe { crate::block::nat_rust_trace_block_references(data.cast(), visitor) },
        CONSTANT_CELL => unsafe { crate::constant::nat_rust_trace_constant(data.cast(), visitor) },
        GLOBAL_ENV_CELL => unsafe { crate::global_env::trace_global_env(cell, visitor) },
        GLOBAL_VARIABLE_INFO_CELL => unsafe { crate::global_variable_info::nat_rust_visit_global_data(data.cast(), visitor) },
        HASH_KEY_CELL => unsafe { crate::hash_object::nat_rust_hash_trace_entry(data.cast(), visitor) },
        LEXICAL_SCOPE_CELL => unsafe { crate::lexical_scope::nat_rust_trace_lexical_scope(data.cast(), visitor) },
        ENV_CELL => unsafe { crate::env::nat_rust_trace_env_references(data.cast(), visitor) },
        LOCAL_VARIABLES_CELL => unsafe { (*data.cast::<crate::env::LocalSlots>()).trace(visitor) },
        METHOD_CELL => unsafe { crate::method::trace_method_cell(crate::method::MethodRef::new_unchecked(cell.cast_mut()), visitor) },
        THROW_CATCH_CELL => unsafe { crate::throw_catch_exception::nat_rust_trace_throw_data(data.cast(), visitor) },
        OBJECT_CELL => unsafe { crate::object::trace_object_cell(cell, visitor) },
        _ => {}
    }
}

/// Releases what a cell owns, before its slot is freed.
///
/// # Safety
///
/// `cell` must be a cell that is being destroyed.
unsafe fn nat_rust_drop_cell(cell: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(CELL_DATA_OFFSET);
    match unsafe { cell.cast::<u8>().read() } {
        BACKTRACE_CELL => unsafe { crate::backtrace::nat_rust_drop_backtrace(data.cast()) },
        BLOCK_CELL | CONSTANT_CELL | ENV_CELL | GLOBAL_VARIABLE_INFO_CELL | HASH_KEY_CELL | LEXICAL_SCOPE_CELL | THROW_CATCH_CELL => {}
        GLOBAL_ENV_CELL => unsafe { crate::global_env::drop_global_env(cell) },
        LOCAL_VARIABLES_CELL => unsafe { core::ptr::drop_in_place(data.cast::<crate::env::LocalSlots>()) },
        METHOD_CELL => unsafe { crate::method::drop_method_cell(crate::method::MethodRef::new_unchecked(cell)) },
        OBJECT_CELL => unsafe { crate::object::drop_object_cell(cell) },
        _ => {}
    }
}

/// Prints one line describing a cell to stderr, for heap dumps.
///
/// # Safety
///
/// `cell` is a live, occupied heap cell.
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
            match crate::object::type_of(object) {
                crate::object::STRING => {
                    let bytes = crate::string_object::string_bytes_address(cell);
                    let length = crate::string_object::string_length_at(cell);
                    unsafe {
                        dprintf(2, c"<StringObject %p string=\"%.*s\">\n".as_ptr(), cell, length.min(c_int::MAX as usize) as c_int, bytes)
                    };
                    return;
                }
                crate::object::SYMBOL => {
                    let name = crate::symbol_object::SymbolRef::expect_ptr(cell).name();
                    unsafe {
                        dprintf(
                            2,
                            c"<SymbolObject %p name=\"%.*s\">\n".as_ptr(),
                            cell,
                            name.len().min(c_int::MAX as usize) as c_int,
                            name.as_ptr(),
                        )
                    };
                    return;
                }
                object_type => crate::object::type_name(object_type),
            }
        }
    };
    unsafe { dprintf(2, c"<%s %p>\n".as_ptr(), name.as_ptr(), cell) };
}
