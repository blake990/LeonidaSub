//! Safe read-only memory inspection, PE header bounds parsing, and wildcard AOB scanning.

use core::ffi::c_void;
use core::mem::{size_of, zeroed};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::time::Instant;

use windows::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY,
};

#[cfg(leonida_msvc_seh)]
extern "C" {
    fn leonida_seh_read(src: *const c_void, dst: *mut c_void, len: usize) -> i32;
    fn leonida_seh_call_ptr1(fn_ptr: *mut c_void, a0: *mut c_void, out: *mut *mut c_void) -> i32;
    fn leonida_seh_call_u32_ptr(fn_ptr: *mut c_void, a0: u32, out: *mut *mut c_void) -> i32;
    fn leonida_seh_call_bone_pos(
        fn_ptr: *mut c_void,
        skel: *mut c_void,
        out_vec4: *mut c_void,
        bone_idx: u32,
    ) -> i32;
    fn leonida_seh_call_ptr_i32(fn_ptr: *mut c_void, a0: *mut c_void, out: *mut i32) -> i32;
}

const READABLE_PROTECT_MASK: u32 = PAGE_READONLY.0
    | PAGE_READWRITE.0
    | PAGE_WRITECOPY.0
    | PAGE_EXECUTE_READ.0
    | PAGE_EXECUTE_READWRITE.0
    | PAGE_EXECUTE_WRITECOPY.0;
const READONLY_PROTECT_MASK: u32 = PAGE_READONLY.0 | PAGE_EXECUTE_READ.0;

const HOT_CACHE_SLOTS: usize = 8;
const HOT_CACHE_MASK: usize = HOT_CACHE_SLOTS - 1;
const MAX_REGION_ENTRIES: usize = 2048;
const NEG_CACHE_SLOTS: usize = 256;
const NEG_CACHE_MASK: usize = NEG_CACHE_SLOTS - 1;
const LARGE_REGION_BYTES: usize = 256 * 1024;
const LARGE_REGION_TTL_MS: u64 = 60_000;
const SMALL_REGION_TTL_MS: u64 = 30_000;
const NEG_CACHE_TTL_MS: u64 = 2_000;
const CLOCK_REFRESH_OPS: u32 = 1024;
const MIN_USER_ADDR: usize = 0x1_0000;
const MAX_USER_ADDR: usize = 0x7FFF_FFFF_0000;

#[derive(Clone, Copy, Default)]
struct CachedRegion {
    base: usize,
    limit: usize,
    expires_ms: u64,
}

#[derive(Clone, Copy, Default)]
struct NegPage {
    page: usize,
    expires_ms: u64,
}

struct ReadableRegionCache {
    epoch: Instant,
    now_ms: u64,
    ops_since_clock: u32,
    hot: [CachedRegion; HOT_CACHE_SLOTS],
    hot_next: usize,
    regions: Vec<CachedRegion>,
    neg_pages: [NegPage; NEG_CACHE_SLOTS],
    vq_calls: u64,
    vq_total_us: u64,
    vq_max_us: u64,
}

impl ReadableRegionCache {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            now_ms: 0,
            ops_since_clock: 0,
            hot: [CachedRegion::default(); HOT_CACHE_SLOTS],
            hot_next: 0,
            regions: Vec::with_capacity(256),
            neg_pages: [NegPage::default(); NEG_CACHE_SLOTS],
            vq_calls: 0,
            vq_total_us: 0,
            vq_max_us: 0,
        }
    }

    #[inline]
    fn refresh_clock(&mut self) -> u64 {
        self.now_ms = self.epoch.elapsed().as_millis() as u64;
        self.ops_since_clock = 0;
        self.now_ms
    }

    #[inline]
    fn current_ms(&mut self) -> u64 {
        self.ops_since_clock = self.ops_since_clock.wrapping_add(1);
        if self.ops_since_clock >= CLOCK_REFRESH_OPS {
            self.refresh_clock()
        } else {
            self.now_ms
        }
    }

    #[inline]
    fn neg_idx(page: usize) -> usize {
        ((page >> 12) ^ (page >> 20)) & NEG_CACHE_MASK
    }

    #[inline]
    fn lookup(&mut self, addr: usize, end: usize) -> Option<bool> {
        let now = self.current_ms();
        for entry in self.hot {
            if entry.base != 0 && addr >= entry.base && end <= entry.limit && now < entry.expires_ms
            {
                return Some(true);
            }
        }
        let pos = self.regions.partition_point(|e| e.base <= addr);
        if pos > 0 {
            let entry = self.regions[pos - 1];
            if addr >= entry.base && end <= entry.limit && now < entry.expires_ms {
                self.hot[self.hot_next] = entry;
                self.hot_next = (self.hot_next + 1) & HOT_CACHE_MASK;
                return Some(true);
            }
        }
        let page = addr & !0xFFF;
        let neg = self.neg_pages[Self::neg_idx(page)];
        if neg.page == page && now < neg.expires_ms {
            return Some(false);
        }
        None
    }

    fn insert_positive(&mut self, base: usize, limit: usize, is_readonly: bool) {
        if base == 0 || limit <= base {
            return;
        }
        let now = self.refresh_clock();
        let is_large = limit - base >= LARGE_REGION_BYTES;
        let ttl = if is_large || is_readonly {
            LARGE_REGION_TTL_MS
        } else {
            SMALL_REGION_TTL_MS
        };
        let rec = CachedRegion {
            base,
            limit,
            expires_ms: now.saturating_add(ttl),
        };

        let mut updated_hot = false;
        for slot in &mut self.hot {
            if slot.base != 0 && slot.base < limit && base < slot.limit {
                if !updated_hot {
                    *slot = rec;
                    updated_hot = true;
                } else {
                    *slot = CachedRegion::default();
                }
            }
        }
        if !updated_hot {
            self.hot[self.hot_next] = rec;
            self.hot_next = (self.hot_next + 1) & HOT_CACHE_MASK;
        }

        let start = self.regions.partition_point(|e| e.limit <= base);
        let end_idx = self.regions.partition_point(|e| e.base < limit);
        if start == end_idx {
            self.regions.insert(start, rec);
        } else {
            self.regions[start] = rec;
            if end_idx > start + 1 {
                self.regions.drain(start + 1..end_idx);
            }
        }

        if self.regions.len() > MAX_REGION_ENTRIES {
            self.regions.retain(|e| now < e.expires_ms);
            if self.regions.len() > MAX_REGION_ENTRIES {
                let mut expiries: Vec<u64> = self.regions.iter().map(|e| e.expires_ms).collect();
                let mid = expiries.len() / 2;
                let (_, &mut cutoff, _) = expiries.select_nth_unstable(mid);
                self.regions.retain(|e| e.expires_ms >= cutoff);
                if self.regions.len() > MAX_REGION_ENTRIES {
                    let drop_count = self.regions.len() - (MAX_REGION_ENTRIES / 2);
                    self.regions.drain(..drop_count);
                }
            }
        }
    }

    #[inline]
    fn invalidate(&mut self, addr: usize) {
        for entry in &mut self.hot {
            if entry.base != 0 && addr >= entry.base && addr < entry.limit {
                *entry = CachedRegion::default();
            }
        }
        let pos = self.regions.partition_point(|e| e.base <= addr);
        if pos > 0 {
            let entry = self.regions[pos - 1];
            if addr >= entry.base && addr < entry.limit {
                self.regions.remove(pos - 1);
            }
        }
        self.insert_negative(addr);
    }

    #[inline]
    fn insert_negative(&mut self, addr: usize) {
        let now = self.refresh_clock();
        let page = addr & !0xFFF;
        self.neg_pages[Self::neg_idx(page)] = NegPage {
            page,
            expires_ms: now.saturating_add(NEG_CACHE_TTL_MS),
        };
    }

    #[inline]
    fn record_vq(&mut self, elapsed_us: u64) {
        self.vq_calls += 1;
        self.vq_total_us += elapsed_us;
        if elapsed_us > self.vq_max_us {
            self.vq_max_us = elapsed_us;
        }
    }
}

static REGION_CACHE: Lazy<Mutex<ReadableRegionCache>> =
    Lazy::new(|| Mutex::new(ReadableRegionCache::new()));

/// Update the shared cache timestamp once per frame so hot `is_readable` calls avoid `Instant::now()`.
pub fn begin_frame() {
    REGION_CACHE.lock().refresh_clock();
}

/// Read and reset the `VirtualQuery` kernel syscall counter for profiling.
pub fn take_virtual_query_count() -> u64 {
    take_virtual_query_stats().0
}

/// Read and reset `(calls, total_us, max_us)` for `VirtualQuery` syscalls across all script threads.
pub fn take_virtual_query_stats() -> (u64, u64, u64) {
    let mut cache = REGION_CACHE.lock();
    let stats = (cache.vq_calls, cache.vq_total_us, cache.vq_max_us);
    cache.vq_calls = 0;
    cache.vq_total_us = 0;
    cache.vq_max_us = 0;
    stats
}

/// Check whether `[addr, addr + len)` is committed and readable according to `VirtualQuery`,
/// accelerated by a shared sorted-interval cache so hot loops across multi-threaded script fibers
/// avoid Windows's per-process VAD lock on 100+ GB virtual-memory processes.
pub fn is_readable(addr: usize, len: usize) -> bool {
    if !(MIN_USER_ADDR..MAX_USER_ADDR).contains(&addr) || len == 0 {
        return false;
    }
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    if end > MAX_USER_ADDR {
        return false;
    }

    if let Some(hit) = REGION_CACHE.lock().lookup(addr, end) {
        return hit;
    }

    let mut cur = addr;
    while cur < end {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        let t0 = Instant::now();
        let queried = unsafe {
            VirtualQuery(
                Some(cur as *const c_void),
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        let elapsed_us = t0.elapsed().as_micros() as u64;
        if queried == 0 || mbi.State != MEM_COMMIT {
            let mut cache = REGION_CACHE.lock();
            cache.record_vq(elapsed_us);
            cache.insert_negative(cur);
            return false;
        }
        let prot = mbi.Protect.0;
        if (prot & PAGE_NOACCESS.0) != 0
            || (prot & PAGE_GUARD.0) != 0
            || (prot & READABLE_PROTECT_MASK) == 0
        {
            let mut cache = REGION_CACHE.lock();
            cache.record_vq(elapsed_us);
            cache.insert_negative(cur);
            return false;
        }

        let region_base = mbi.BaseAddress as usize;
        let region_end = region_base.saturating_add(mbi.RegionSize);
        if region_end <= cur {
            let mut cache = REGION_CACHE.lock();
            cache.record_vq(elapsed_us);
            cache.insert_negative(cur);
            return false;
        }
        let is_readonly = (prot & READONLY_PROTECT_MASK) != 0;
        {
            let mut cache = REGION_CACHE.lock();
            cache.record_vq(elapsed_us);
            cache.insert_positive(region_base, region_end, is_readonly);
        }
        cur = region_end;
    }
    true
}

#[inline]
fn seh_read_raw(addr: usize, dst: *mut u8, len: usize) -> bool {
    #[cfg(leonida_msvc_seh)]
    unsafe {
        leonida_seh_read(addr as *const c_void, dst.cast::<c_void>(), len) != 0
    }
    #[cfg(not(leonida_msvc_seh))]
    {
        use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut read = 0usize;
        unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                addr as *const c_void,
                dst.cast::<c_void>(),
                len,
                Some(&mut read),
            )
            .is_ok()
                && read == len
        }
    }
}

/// Safely copy a `Copy` value from `addr` after `VirtualQuery` validation and SEH guarding.
pub fn read_copy<T: Copy>(addr: usize) -> Option<T> {
    let len = size_of::<T>();
    if !is_readable(addr, len) {
        return None;
    }
    let mut val = core::mem::MaybeUninit::<T>::uninit();
    if !seh_read_raw(addr, val.as_mut_ptr().cast::<u8>(), len) {
        REGION_CACHE.lock().invalidate(addr);
        return None;
    }
    Some(unsafe { val.assume_init() })
}

/// Safely read a pointer-sized integer from `addr`.
#[inline]
pub fn read_ptr(addr: usize) -> Option<usize> {
    read_copy::<usize>(addr)
}

/// Safely copy bytes from `addr` into `buf` using `VirtualQuery` validation and SEH guarding.
pub fn read_bytes(addr: usize, buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    if !is_readable(addr, buf.len()) {
        return false;
    }
    if !seh_read_raw(addr, buf.as_mut_ptr(), buf.len()) {
        REGION_CACHE.lock().invalidate(addr);
        return false;
    }
    true
}

/// Alias for `read_bytes` highlighting SEH-guarded reads with cache invalidation on fault.
#[inline]
pub fn read_bytes_seh(addr: usize, buf: &mut [u8]) -> bool {
    read_bytes(addr, buf)
}

/// Invoke `fn(void*) -> void*` guarded by Windows x64 SEH on MSVC.
///
/// # Safety
/// `fn_addr` must point to a valid function with signature `extern "C" fn(*mut c_void) -> *mut c_void`.
pub unsafe fn safe_call_ptr1(fn_addr: usize, arg0: usize) -> Option<usize> {
    #[cfg(leonida_msvc_seh)]
    {
        let mut out: *mut c_void = core::ptr::null_mut();
        let ok = leonida_seh_call_ptr1(fn_addr as *mut c_void, arg0 as *mut c_void, &mut out);
        (ok != 0).then_some(out as usize)
    }
    #[cfg(not(leonida_msvc_seh))]
    {
        let f: unsafe extern "C" fn(*mut c_void) -> *mut c_void = core::mem::transmute(fn_addr);
        Some(f(arg0 as *mut c_void) as usize)
    }
}

/// Invoke `fn(uint32_t) -> void*` guarded by Windows x64 SEH on MSVC.
///
/// # Safety
/// `fn_addr` must point to a valid function with signature `extern "C" fn(u32) -> *mut c_void`.
pub unsafe fn safe_call_u32_ptr(fn_addr: usize, arg0: u32) -> Option<usize> {
    #[cfg(leonida_msvc_seh)]
    {
        let mut out: *mut c_void = core::ptr::null_mut();
        let ok = leonida_seh_call_u32_ptr(fn_addr as *mut c_void, arg0, &mut out);
        (ok != 0).then_some(out as usize)
    }
    #[cfg(not(leonida_msvc_seh))]
    {
        let f: unsafe extern "C" fn(u32) -> *mut c_void = core::mem::transmute(fn_addr);
        Some(f(arg0) as usize)
    }
}

/// Invoke `fn(void*, void*, uint32_t)` guarded by Windows x64 SEH on MSVC.
///
/// # Safety
/// `fn_addr` must point to a valid function with signature `extern "C" fn(*mut c_void, *mut c_void, u32)`.
pub unsafe fn safe_call_bone_pos(
    fn_addr: usize,
    skel: usize,
    out_vec4: *mut [f32; 4],
    bone_idx: u32,
) -> bool {
    #[cfg(leonida_msvc_seh)]
    {
        leonida_seh_call_bone_pos(
            fn_addr as *mut c_void,
            skel as *mut c_void,
            out_vec4.cast::<c_void>(),
            bone_idx,
        ) != 0
    }
    #[cfg(not(leonida_msvc_seh))]
    {
        let f: unsafe extern "C" fn(*mut c_void, *mut [f32; 4], u32) =
            core::mem::transmute(fn_addr);
        f(skel as *mut c_void, out_vec4, bone_idx);
        true
    }
}

/// Invoke `fn(void*) -> int32_t` guarded by Windows x64 SEH on MSVC.
///
/// # Safety
/// `fn_addr` must point to a valid function with signature `extern "C" fn(*mut c_void) -> i32`.
pub unsafe fn safe_call_ptr_i32(fn_addr: usize, arg0: usize) -> Option<i32> {
    #[cfg(leonida_msvc_seh)]
    {
        let mut out: i32 = 0;
        let ok = leonida_seh_call_ptr_i32(fn_addr as *mut c_void, arg0 as *mut c_void, &mut out);
        (ok != 0).then_some(out)
    }
    #[cfg(not(leonida_msvc_seh))]
    {
        let f: unsafe extern "C" fn(*mut c_void) -> i32 = core::mem::transmute(fn_addr);
        Some(f(arg0 as *mut c_void))
    }
}

/// Safely read a NUL-terminated C string up to `max_len` bytes.
pub fn read_cstr(addr: usize, max_len: usize) -> Option<String> {
    if addr == 0 || max_len == 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(max_len.min(256));
    for i in 0..max_len {
        let b = read_copy::<u8>(addr + i)?;
        if b == 0 {
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        bytes.push(b);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Parsed PE64 image and `.text` section bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeImageBounds {
    pub image_base: usize,
    pub image_size: usize,
    pub text_start: usize,
    pub text_size: usize,
}

impl PeImageBounds {
    /// Parse PE32+ headers from a mapped module base address.
    pub fn from_base(base: usize) -> Option<Self> {
        let dos_magic = read_copy::<u16>(base)?;
        if dos_magic != 0x5A4D {
            return None;
        }
        let e_lfanew = read_copy::<i32>(base + 0x3C)?;
        if e_lfanew <= 0 {
            return None;
        }
        let nt = base.checked_add(e_lfanew as usize)?;
        let nt_sig = read_copy::<u32>(nt)?;
        if nt_sig != 0x0000_4550 {
            return None;
        }

        let num_sections = read_copy::<u16>(nt + 6)? as usize;
        let opt_size = read_copy::<u16>(nt + 20)? as usize;
        let opt_magic = read_copy::<u16>(nt + 24)?;
        if opt_magic != 0x020B {
            // Require PE32+ (64-bit).
            return None;
        }
        let image_size = read_copy::<u32>(nt + 24 + 56)? as usize;
        let sec_table = nt + 24 + opt_size;

        let mut text_start = base;
        let mut text_size = image_size;
        for i in 0..num_sections {
            let sec = sec_table + i * 40;
            let mut name = [0u8; 8];
            if !read_bytes(sec, &mut name) {
                break;
            }
            if &name[..5] == b".text" {
                let vsize = read_copy::<u32>(sec + 8)? as usize;
                let rva = read_copy::<u32>(sec + 12)? as usize;
                text_start = base + rva;
                text_size = vsize;
                break;
            }
        }

        Some(Self {
            image_base: base,
            image_size,
            text_start,
            text_size,
        })
    }

    /// Return a byte slice over `.text` if the entire section is readable.
    ///
    /// # Safety
    /// Caller must ensure the target module remains mapped for `'a`.
    pub unsafe fn text_slice<'a>(&self) -> Option<&'a [u8]> {
        if !is_readable(self.text_start, self.text_size) {
            return None;
        }
        Some(core::slice::from_raw_parts(
            self.text_start as *const u8,
            self.text_size,
        ))
    }
}

/// Parse an IDA-style wildcard pattern like `"48 8B 05 ? ? ? ?"`.
pub fn parse_pattern(pattern: &str) -> Option<Vec<Option<u8>>> {
    let mut out = Vec::new();
    for tok in pattern.split_whitespace() {
        if tok == "?" || tok == "??" {
            out.push(None);
        } else {
            let byte = u8::from_str_radix(tok, 16).ok()?;
            out.push(Some(byte));
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Find the first offset in `haystack` matching `pattern` (e.g. `"48 8B 05 ? ? ? ?"`).
pub fn find_pattern(haystack: &[u8], pattern: &str) -> Option<usize> {
    let pat = parse_pattern(pattern)?;
    let pat_len = pat.len();
    if pat_len == 0 || pat_len > haystack.len() {
        return None;
    }
    let anchor = pat
        .iter()
        .enumerate()
        .filter_map(|(idx, &b)| b.map(|byte| (idx, byte)))
        .min_by_key(|&(_, byte)| match byte {
            0x00 | 0x48 | 0x8B | 0x89 | 0xCC | 0xFF => 2u8,
            0x0F | 0x44 | 0x4C | 0xE8 | 0xE9 => 1u8,
            _ => 0u8,
        });
    let Some((anchor_idx, anchor_byte)) = anchor else {
        return Some(0);
    };
    let last_start = haystack.len() - pat_len;
    let mut start = 0usize;
    while start <= last_start {
        let search_slice = &haystack[start + anchor_idx..=last_start + anchor_idx];
        let rel = search_slice.iter().position(|&b| b == anchor_byte)?;
        let candidate = start + rel;
        let window = &haystack[candidate..candidate + pat_len];
        if window
            .iter()
            .zip(pat.iter())
            .all(|(&b, &p)| p.is_none_or(|v| b == v))
        {
            return Some(candidate);
        }
        start = candidate + 1;
    }
    None
}

/// Resolve an x86-64 RIP-relative `rel32` displacement.
///
/// `target = instr_addr + instr_len + *(i32*)(instr_addr + disp_offset)`
#[inline]
pub fn resolve_rip_rel32(instr_addr: usize, disp_offset: usize, instr_len: usize) -> Option<usize> {
    let disp = read_copy::<i32>(instr_addr.checked_add(disp_offset)?)?;
    let next_ip = instr_addr.checked_add(instr_len)?;
    next_ip.checked_add_signed(disp as isize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    static TEST_CACHE_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    #[test]
    fn null_and_invalid_memory_never_crash() {
        let _guard = TEST_CACHE_LOCK.lock();
        assert!(!is_readable(0, 4));
        assert!(!is_readable(0x1000, 4));
        assert!(!is_readable(0xFFFF_8000_0000_0000, 8));
        assert!(!is_readable(MAX_USER_ADDR - 4, 8));
        assert!(read_copy::<u64>(0).is_none());
        assert!(read_ptr(0).is_none());
        assert!(read_cstr(0, 32).is_none());
    }

    #[test]
    fn local_memory_and_cstr_read() {
        let _guard = TEST_CACHE_LOCK.lock();
        let val: u64 = 0xDEAD_BEEF_CAFE_BABE;
        let addr = &val as *const u64 as usize;
        assert!(is_readable(addr, size_of::<u64>()));
        assert_eq!(read_copy::<u64>(addr), Some(val));

        let s = b"LeonidaSub\0";
        assert_eq!(
            read_cstr(s.as_ptr() as usize, 32).as_deref(),
            Some("LeonidaSub")
        );
    }

    #[test]
    fn pattern_matching_and_rip_rel32() {
        let buf = [0x90u8, 0x48, 0x8B, 0x05, 0x10, 0x00, 0x00, 0x00, 0xC3];
        let off = find_pattern(&buf, "48 8B 05 ? ? ? ?").expect("pattern match");
        assert_eq!(off, 1);

        let instr_addr = buf.as_ptr() as usize + off;
        let resolved = resolve_rip_rel32(instr_addr, 3, 7).expect("rip rel32");
        assert_eq!(resolved, instr_addr + 7 + 0x10);
    }

    #[test]
    fn region_cache_eliminates_repeated_virtual_queries_and_caches_negatives() {
        let _guard = TEST_CACHE_LOCK.lock();
        let val: u64 = 0x1234_5678_9ABC_DEF0;
        let addr = &val as *const u64 as usize;
        begin_frame();
        let _ = take_virtual_query_stats();

        assert!(is_readable(addr, size_of::<u64>()));
        let (first_calls, _, _) = take_virtual_query_stats();
        assert!(first_calls <= 1);

        for _ in 0..100 {
            assert!(is_readable(addr, size_of::<u64>()));
        }
        let (cached_calls, _, _) = take_virtual_query_stats();
        assert_eq!(cached_calls, 0);

        // High unmapped user-space address should hit negative cache on repeat queries.
        let unmapped = 0x7000_1234_5000usize;
        assert!(!is_readable(unmapped, 8));
        let _ = take_virtual_query_stats();
        for _ in 0..100 {
            assert!(!is_readable(unmapped, 8));
        }
        let (neg_calls, _, _) = take_virtual_query_stats();
        assert_eq!(neg_calls, 0);
    }

    #[test]
    fn region_cache_is_shared_across_threads() {
        let _guard = TEST_CACHE_LOCK.lock();
        let buf = Box::new([0x55u8; 64]);
        let addr = buf.as_ptr() as usize;
        begin_frame();

        std::thread::spawn(move || {
            assert!(is_readable(addr, 64));
        })
        .join()
        .expect("worker thread");

        let _ = take_virtual_query_stats();
        for _ in 0..50 {
            assert!(is_readable(addr, 64));
        }
        let (calls, _, _) = take_virtual_query_stats();
        assert_eq!(calls, 0);
        drop(buf);
    }

    #[test]
    fn sorted_interval_cache_handles_many_large_regions_and_invalidation() {
        let mut cache = ReadableRegionCache::new();
        // Insert 128 distinct 1 MiB regions (far beyond the old 8-slot large cache).
        for i in 0..128usize {
            let base = 0x1_0000_0000 + i * 0x20_0000;
            cache.insert_positive(base, base + 0x10_0000, false);
        }
        for i in 0..128usize {
            let base = 0x1_0000_0000 + i * 0x20_0000;
            // Probe non-adjacent offsets deep inside each 1 MiB region.
            assert_eq!(cache.lookup(base + 0x7_1234, base + 0x7_123C), Some(true));
        }
        // Invalidate one region and verify its page becomes negative while neighbors stay valid.
        let victim = 0x1_0000_0000 + 42 * 0x20_0000 + 0x1_2000;
        cache.invalidate(victim);
        assert_eq!(cache.lookup(victim, victim + 8), Some(false));
        let neighbor = 0x1_0000_0000 + 43 * 0x20_0000 + 0x1_2000;
        assert_eq!(cache.lookup(neighbor, neighbor + 8), Some(true));
    }

    #[test]
    fn pe_bounds_self_module() {
        let _guard = TEST_CACHE_LOCK.lock();
        let hmod = unsafe { GetModuleHandleW(None).expect("current exe module") };
        let bounds = PeImageBounds::from_base(hmod.0 as usize).expect("PE32+ bounds");
        assert_eq!(bounds.image_base, hmod.0 as usize);
        assert!(bounds.image_size > 0);
        assert!(bounds.text_size > 0);
    }

    #[test]
    fn seh_read_catches_faulting_address_and_find_pattern_handles_edge_cases() {
        let mut buf = [0u8; 8];
        assert!(!seh_read_raw(0x1000, buf.as_mut_ptr(), buf.len()));

        assert_eq!(find_pattern(&[0xAA, 0xBB, 0xCC], "? ?"), Some(0));
        assert_eq!(find_pattern(&[0xAA, 0xBB], "AA BB CC"), None);
        assert_eq!(
            find_pattern(
                &[0x48, 0x8B, 0x05, 0x48, 0x8B, 0x05, 0x12, 0x34],
                "48 8B 05 ? 34"
            ),
            Some(3)
        );
    }
}
