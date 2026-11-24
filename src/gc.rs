use crate::Status;
use core::{
    ffi::{c_int, c_void},
    mem::size_of,
};

// The C++ visitor borrows an opaque handle during collection.
struct MarkStack {
    cells: *mut *const c_void,
    length: usize,
    capacity: usize,
    mark_offset: usize,
}

#[repr(C)]
pub(crate) struct SweepStats {
    live: usize,
    dead: usize,
}

#[repr(C)]
pub(crate) struct SweepAllocator {
    registry: *const BlockRegistry,
    free_blocks: *mut *mut BlockSlots,
    free_cells: *mut usize,
}

#[repr(C)]
pub(crate) struct SweepLayout {
    slots_offset: usize,
    memory_offset: usize,
    next_block_offset: usize,
    mark_offset: usize,
}

#[repr(C)]
pub(crate) struct HeapAllocationState {
    free_cells: usize,
    total_cells: usize,
    allocations_since_check: usize,
}

#[repr(u8)]
pub(crate) enum AllocationAction {
    None,
    Collect,
    CollectAndReset,
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_heap_size_class(size: usize) -> usize {
    match size {
        0..=64 => 0,
        65..=128 => 1,
        129..=256 => 2,
        257..=512 => 3,
        513..=1024 => 4,
        _ => usize::MAX,
    }
}

/// # Safety
///
/// The heap lock protects the initialized allocation state.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_prepare_heap_allocation(
    allocation: *mut HeapAllocationState,
    enabled: bool,
    always_collect: bool,
) -> AllocationAction {
    const CHECK_INTERVAL: usize = 1_000;
    const MIN_FREE_PERCENT: usize = 5;

    if !enabled {
        return AllocationAction::None;
    }
    if always_collect {
        return AllocationAction::Collect;
    }
    let state = unsafe { &mut *allocation };
    let previous_count = state.allocations_since_check;
    state.allocations_since_check = previous_count.wrapping_add(1);
    if previous_count < CHECK_INTERVAL {
        return AllocationAction::None;
    }
    let free_percent = state.free_cells.wrapping_mul(100).checked_div(state.total_cells);
    if free_percent.is_some_and(|percent| percent < MIN_FREE_PERCENT) {
        // The caller resets the counter after collection completes.
        return AllocationAction::CollectAndReset;
    }
    state.allocations_since_check = 0;
    AllocationAction::None
}

/// # Safety
///
/// The heap lock protects the initialized allocation state and the scheduled
/// collection has completed.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_finish_heap_allocation_check(
    allocation: *mut HeapAllocationState,
) {
    unsafe { (*allocation).allocations_since_check = 0 };
}

/// # Safety
///
/// The heap lock protects the initialized allocation state and the new slots
/// have been registered with the allocator.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_heap_block_added(
    allocation: *mut HeapAllocationState,
    added_cells: usize,
) {
    let state = unsafe { &mut *allocation };
    state.free_cells = state.free_cells.wrapping_add(added_cells);
    state.total_cells = state.total_cells.wrapping_add(added_cells);
}

// Keep the occupancy capacity in sync with HEAP_CELL_COUNT_MAX.
const MAX_BLOCK_SLOTS: usize = 32 * 1024 / 64;

#[repr(C)]
struct FreeSlot {
    next: *mut FreeSlot,
    index: usize,
}

#[repr(C)]
pub(crate) struct BlockSlots {
    next_free_block: *mut BlockSlots,
    free_list: *mut FreeSlot,
    cell_size: usize,
    total_count: usize,
    free_count: usize,
    on_free_list: bool,
    occupied: [bool; MAX_BLOCK_SLOTS],
}

#[repr(C)]
pub(crate) struct BlockRegistry {
    by_address: *mut *mut c_void,
    first: *mut c_void,
    count: usize,
    capacity: usize,
}

impl BlockRegistry {
    fn find(&self, address: usize) -> *mut u8 {
        let index = self.lower_bound(address);
        if index < self.count {
            let block = unsafe { self.by_address.add(index).read() };
            if block as usize == address {
                return block.cast();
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
        let blocks = unsafe { realloc(self.by_address.cast(), bytes) }.cast::<*mut c_void>();
        if blocks.is_null() {
            return false;
        }
        self.by_address = blocks;
        self.capacity = capacity;
        true
    }
}

/// # Safety
///
/// The size is the nonzero power-of-two block alignment and allocation size.
/// The caller constructs the block in the returned storage and frees it
/// with the C allocator after destruction.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_allocate_block_memory(size: usize) -> *mut c_void {
    unsafe { aligned_alloc(size, size) }
}

/// # Safety
///
/// The caller holds the heap lock and passes a live, unregistered heap block
/// and its writable link slot. Blocks stay live while in the registry.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_register_heap_block(
    registry: *mut BlockRegistry,
    block: *mut c_void,
    next: *mut *mut c_void,
) -> bool {
    let registry = unsafe { &mut *registry };
    if registry.count == registry.capacity && !registry.grow() {
        return false;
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
        next.write(registry.first);
    }
    // Prepending leaves a sweep already walking the chain undisturbed.
    registry.first = block;
    registry.count = registry.count.wrapping_add(1);
    true
}

/// # Safety
///
/// The caller destroys the registry exactly once after its blocks are gone.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_block_registry(registry: *mut BlockRegistry) {
    unsafe { free((*registry).by_address.cast()) };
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_block_slots(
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_link_free_block(
    head: *mut *mut BlockSlots,
    slots: *mut BlockSlots,
) -> bool {
    let block = unsafe { &mut *slots };
    if block.on_free_list {
        return false;
    }
    block.next_free_block = unsafe { head.read() };
    block.on_free_list = true;
    unsafe { head.write(slots) };
    true
}

/// # Safety
///
/// The heap lock protects the allocator's list. Every linked block has free
/// slots. The caller constructs its cell in place before releasing the lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_allocate_from_free_block(
    head: *mut *mut BlockSlots,
    allocation: *mut HeapAllocationState,
) -> *mut c_void {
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
        let state = unsafe { &mut *allocation };
        state.free_cells = state.free_cells.wrapping_sub(1);
    }
    cell
}

/// # Safety
///
/// The caller exclusively owns the initialized block. The live cell is in
/// that block and the caller destroys it before publishing the free slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_begin_release_slot(
    slots: *mut BlockSlots,
    memory: *const u8,
    cell: *const c_void,
) -> usize {
    let slots = unsafe { &mut *slots };
    let Some(index) = slots.index_of(memory, cell as usize) else {
        return usize::MAX;
    };
    unsafe { slots.occupied.as_mut_ptr().add(index).write(false) };
    index
}

/// # Safety
///
/// The caller exclusively owns the block and has destroyed the cell at index.
/// The slot was made unoccupied by nat_rust_begin_release_slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_finish_release_slot(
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

#[repr(C)]
pub(crate) struct RootScan {
    registries: [*const BlockRegistry; 5],
    lowest_address: usize,
    highest_address: usize,
    block_mask: usize,
    slots_offset: usize,
    memory_offset: usize,
}

impl RootScan {
    // All registries and their blocks must remain live under the heap lock.
    unsafe fn find_root(&self, word: usize) -> Option<*mut c_void> {
        if word == 0 || word & 0b111 != 0 || word < self.lowest_address || word > self.highest_address {
            return None;
        }
        let address = word & self.block_mask;
        let mut index = 0;
        while index < self.registries.len() {
            let registry = unsafe { &*self.registries.as_ptr().add(index).read() };
            let block = registry.find(address);
            if !block.is_null() {
                // Use the registered block's pointer to access its storage.
                let slots = unsafe { &*block.add(self.slots_offset).cast::<BlockSlots>() };
                let memory = unsafe { block.add(self.memory_offset) };
                let slot = slots.index_of(memory, word)?;
                if unsafe { slots.occupied.as_ptr().add(slot).read() } {
                    return Some(unsafe { memory.add(word.wrapping_sub(memory as usize)).cast() });
                }
                return None;
            }
            index = index.wrapping_add(1);
        }
        None
    }
}

/// # Safety
///
/// The caller holds the heap lock. The scan describes live registries and
/// their C++ blocks. The input contains count initialized words and the
/// output has room for up to count cell pointers.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_find_roots(
    scan: *const RootScan,
    words: *const usize,
    count: usize,
    roots: *mut *mut c_void,
) -> usize {
    let scan = unsafe { &*scan };
    let mut index = 0;
    let mut found = 0usize;
    while index < count {
        let word = unsafe { words.add(index).read() };
        if let Some(root) = unsafe { scan.find_root(word) } {
            unsafe { roots.add(found).write(root) };
            found = found.wrapping_add(1);
        }
        index = index.wrapping_add(1);
    }
    found
}

/// # Safety
///
/// The block and its occupancy map must be live under the heap lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_next_occupied_slot(
    slots: *const BlockSlots,
    mut index: usize,
) -> usize {
    let slots = unsafe { &*slots };
    let occupied = slots.occupied.as_ptr();
    while index < slots.total_count {
        if unsafe { occupied.add(index).read() } {
            return index;
        }
        index = index.wrapping_add(1);
    }
    slots.total_count
}

extern "C" {
    fn aligned_alloc(alignment: usize, size: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, size: usize) -> *mut c_void;
    fn memset(address: *mut c_void, value: c_int, size: usize) -> *mut c_void;
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn nat_rust_gc_pause_threads(native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_gc_resume_threads(native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_gc_gather_roots(
        collection: *mut c_void,
        worklist: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_gc_clear_marks(collection: *mut c_void);
    fn nat_rust_gc_sweep(
        collection: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_visit_marked_cell(
        collection: *mut c_void,
        cell: *const c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_sweep_cell_collectible(
        cell: *mut c_void,
        collectible: *mut bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_destroy_sweep_cell(cell: *mut c_void);
}

// The offset is supplied by C++ for its mutable mark bit in a live Cell.
unsafe fn mark_bit(cell: *const c_void, mark_offset: usize) -> *mut bool {
    unsafe { cell.cast::<u8>().add(mark_offset).cast_mut().cast() }
}

/// # Safety
///
/// The caller supplies a live cell's writable mark bit under the heap lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_clear_cell_mark(mark: *mut bool) {
    unsafe { mark.write(false) };
}

/// # Safety
///
/// The caller holds the heap lock and supplies live registries, allocators,
/// allocation state, and exception outputs. The layout describes their live
/// blocks and C++ cells. When non-null, stats points to initialized totals.
/// A reclaim callback can add blocks, but must preserve existing block links.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_sweep_heap(
    allocators: *const SweepAllocator,
    count: usize,
    layout: *const SweepLayout,
    allocation: *mut HeapAllocationState,
    stats: *mut SweepStats,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let layout = unsafe { &*layout };
    let mut index = 0;
    while index < count {
        let allocator = unsafe { &*allocators.add(index) };
        let mut block = unsafe { (*allocator.registry).first.cast::<u8>() };
        while !block.is_null() {
            let status = unsafe {
                sweep_block(
                    block,
                    allocator,
                    layout,
                    allocation,
                    stats,
                    native_exception,
                    payload,
                )
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
            block = unsafe { block.add(layout.next_block_offset).cast::<*mut u8>().read() };
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

unsafe fn sweep_block(
    block: *mut u8,
    allocator: &SweepAllocator,
    layout: &SweepLayout,
    allocation: *mut HeapAllocationState,
    stats: *mut SweepStats,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let slots = unsafe { block.add(layout.slots_offset).cast::<BlockSlots>() };
    let occupied = unsafe { core::ptr::addr_of_mut!((*slots).occupied).cast::<bool>() };
    let length = unsafe { (*slots).total_count };
    let stride = unsafe { (*slots).cell_size };
    let memory = unsafe { block.add(layout.memory_offset) };
    let mut index = 0;
    while index < length {
        let slot = index;
        index = index.wrapping_add(1);
        if !unsafe { occupied.add(slot).read() } {
            continue;
        }
        let cell = unsafe { memory.add(slot.wrapping_mul(stride)).cast() };
        let mark = unsafe { mark_bit(cell, layout.mark_offset) };
        let mut collectible = false;
        if !unsafe { mark.read() } {
            let status = unsafe {
                nat_rust_sweep_cell_collectible(cell, &mut collectible, native_exception, payload)
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        if collectible {
            // Hide this cell from scans while its destructor runs. A destructor
            // can allocate and consume the block's remaining free slots.
            unsafe {
                occupied.add(slot).write(false);
                nat_rust_destroy_sweep_cell(cell);
                nat_rust_finish_release_slot(slots, cell.cast(), slot);
                if nat_rust_link_free_block(allocator.free_blocks, slots) {
                    let free = allocator.free_cells;
                    free.write(free.read().wrapping_add((*slots).free_count));
                }
            }
            let state = unsafe { &mut *allocation };
            state.free_cells = state.free_cells.wrapping_add(1);
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.dead = stats.dead.wrapping_add(1);
            }
        } else {
            unsafe { mark.write(false) };
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.live = stats.live.wrapping_add(1);
            }
        }
    }
    Status::Ok
}

impl MarkStack {
    fn new(mark_offset: usize) -> Self {
        Self {
            cells: core::ptr::null_mut(),
            length: 0,
            capacity: 0,
            mark_offset,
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

impl Drop for MarkStack {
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
    (unsafe { mark_bit(cell, stack.mark_offset).read() }) || stack.push(cell)
}

/// # Safety
///
/// The caller keeps the worklist, collection, and output slots live. The visitor
/// may enqueue more cells in this same worklist.
unsafe fn mark_cells(
    stack: *mut MarkStack,
    collection: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    loop {
        // Finish borrowing the worklist before visiting children, since the
        // callback can grow it.
        let Some(cell) = (unsafe { (&mut *stack).pop() }) else {
            return Status::Ok;
        };
        unsafe { mark_bit(cell, (*stack).mark_offset).write(true) };
        let status =
            unsafe { nat_rust_visit_marked_cell(collection, cell, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
}

/// # Safety
///
/// The main thread holds the heap lock. The collection context and outcome
/// slots stay live throughout the cycle. Successful bridge callbacks leave
/// the exception and payload slots untouched. The mark offset identifies the
/// mutable mark bit within a C++ Cell.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_run_gc_cycle(
    collection: *mut c_void,
    mark_offset: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let pause = unsafe { nat_rust_gc_pause_threads(native_exception, payload) };
    if !matches!(pause, Status::Ok) {
        return pause;
    }

    let mut worklist = MarkStack::new(mark_offset);
    let stack = core::ptr::addr_of_mut!(worklist);
    let roots =
        unsafe { nat_rust_gc_gather_roots(collection, stack.cast(), native_exception, payload) };
    let mark = if matches!(roots, Status::Ok) {
        unsafe { mark_cells(stack, collection, native_exception, payload) }
    } else {
        roots
    };
    if !matches!(mark, Status::Ok) {
        unsafe { nat_rust_gc_clear_marks(collection) };
    }

    let resume = unsafe { nat_rust_gc_resume_threads(native_exception, payload) };
    if !matches!(resume, Status::Ok) {
        unsafe { nat_rust_gc_clear_marks(collection) };
        return resume;
    }
    if !matches!(mark, Status::Ok) {
        return mark;
    }

    let sweep = unsafe { nat_rust_gc_sweep(collection, native_exception, payload) };
    if !matches!(sweep, Status::Ok) {
        unsafe { nat_rust_gc_clear_marks(collection) };
    }
    sweep
}
