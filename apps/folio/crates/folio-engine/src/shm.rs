//! Memory the app and a worker share: a small control block (atomics) and an arena the worker
//! renders bitmaps into. Both are anonymous shared memory (memfd on Linux, an unlinked
//! `shm_open` object on macOS) created by the app and inherited by the worker as file
//! descriptors, so nothing is ever visible in the file system.
//!
//! Arena: [`SLOTS`] slots of [`SLOT_BYTES`]. The worker claims a free slot (its `busy` word set to
//! the request id), renders into it, and reports it; the app's reader thread copies the bitmap
//! out and frees the slot. Pages of the arena are only committed when touched, and
//! [`Shm::punch`] gives them back when the worker goes idle.
//!
//! Control block (u64 words): a ring of cancelled request ids the worker's pdfium pause callback
//! checks mid-render, the two slot words, and the id of the request being rendered.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SLOTS: usize = 2;
/// The biggest bitmap a request may ask for (16 M pixels, BGRA)
pub const SLOT_BYTES: usize = 64 << 20;
pub const ARENA_BYTES: usize = SLOTS * SLOT_BYTES;
pub const CONTROL_BYTES: usize = 4096;

const CANCEL_RING: usize = 16;
const W_MAGIC: usize = 0;
const W_RING_POS: usize = 1;
const W_RING: usize = 2; // ..2 + CANCEL_RING
const W_SLOTS: usize = W_RING + CANCEL_RING; // ..+ SLOTS
const W_RUNNING: usize = W_SLOTS + SLOTS;
const MAGIC: u64 = 0x464f_4c49_4f01; // "FOLIO" v1

/// A shared mapping of a memory file descriptor
pub struct Shm {
    fd: OwnedFd,
    ptr: *mut u8,
    len: usize,
}

// The mapping is plain shared memory; every access through it is either atomic (the control
// block) or follows the slot protocol above
unsafe impl Send for Shm {}
unsafe impl Sync for Shm {}

impl Shm {
    /// New zeroed shared memory, `len` bytes, close-on-exec (the worker gets it explicitly)
    pub fn create(name: &str, len: usize) -> io::Result<Shm> {
        let fd = anon_fd(name)?;
        // SAFETY: fd is ours and open
        if unsafe { libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Self::map(fd, len)
    }

    /// Map a descriptor inherited from the app
    ///
    /// # Safety
    /// `fd` must be an open shared-memory descriptor of at least `len` bytes, owned by nobody else.
    pub unsafe fn from_raw_fd(fd: RawFd, len: usize) -> io::Result<Shm> {
        Self::map(OwnedFd::from_raw_fd(fd), len)
    }

    fn map(fd: OwnedFd, len: usize) -> io::Result<Shm> {
        // SAFETY: a fresh shared mapping of a descriptor we own
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Shm { fd, ptr: ptr as *mut u8, len })
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn ptr(&self) -> *mut u8 {
        self.ptr
    }

    /// Give `off..off + len` back to the OS (it reads as zeros again). Linux only; elsewhere a no-op.
    pub fn punch(&self, off: usize, len: usize) {
        #[cfg(target_os = "linux")]
        // SAFETY: a valid descriptor; a range inside the file
        unsafe {
            libc::fallocate(
                self.fd.as_raw_fd(),
                libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                off as libc::off_t,
                len.min(self.len.saturating_sub(off)) as libc::off_t,
            );
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (off, len);
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: our own mapping
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

#[cfg(target_os = "linux")]
fn anon_fd(name: &str) -> io::Result<OwnedFd> {
    let cname = std::ffi::CString::new(name).unwrap_or_default();
    // SAFETY: a valid C string
    let fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: just created, ours
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(not(target_os = "linux"))]
fn anon_fd(name: &str) -> io::Result<OwnedFd> {
    use std::sync::atomic::AtomicU32;
    static SEQ: AtomicU32 = AtomicU32::new(0);
    // shm_open names are short on macOS (31 bytes)
    let unique = format!("/fo{}{}{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed), &name[..name.len().min(4)]);
    let cname = std::ffi::CString::new(unique).unwrap_or_default();
    // SAFETY: a valid C string; the object is unlinked at once, so only the descriptor names it
    let fd = unsafe { libc::shm_open(cname.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        libc::shm_unlink(cname.as_ptr());
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// The control block, over a [`Shm`] of [`CONTROL_BYTES`]
pub struct Control {
    shm: Shm,
}

impl Control {
    /// The app's side: a fresh block
    pub fn create() -> io::Result<Control> {
        let c = Control { shm: Shm::create("folio-ctl", CONTROL_BYTES)? };
        c.word(W_MAGIC).store(MAGIC, Ordering::Release);
        Ok(c)
    }

    /// The worker's side
    pub fn open(shm: Shm) -> io::Result<Control> {
        if shm.len() < CONTROL_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "control block too small"));
        }
        let c = Control { shm };
        if c.word(W_MAGIC).load(Ordering::Acquire) != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a Folio control block"));
        }
        Ok(c)
    }

    pub fn fd(&self) -> RawFd {
        self.shm.fd()
    }

    fn word(&self, i: usize) -> &AtomicU64 {
        debug_assert!((i + 1) * 8 <= CONTROL_BYTES);
        // SAFETY: inside the mapping, 8-aligned (mmap is page-aligned), only used atomically
        unsafe { &*(self.shm.ptr().add(i * 8) as *const AtomicU64) }
    }

    /// App: stop request `id` if it is rendering (or about to)
    pub fn cancel(&self, id: u64) {
        let pos = self.word(W_RING_POS).fetch_add(1, Ordering::Relaxed) as usize % CANCEL_RING;
        self.word(W_RING + pos).store(id, Ordering::Release);
    }

    /// Worker: has `id` been cancelled (recently; the ring keeps the last few)?
    pub fn is_cancelled(&self, id: u64) -> bool {
        id != 0 && (0..CANCEL_RING).any(|i| self.word(W_RING + i).load(Ordering::Acquire) == id)
    }

    /// The request holding `slot`, or 0
    pub fn slot_owner(&self, slot: usize) -> u64 {
        self.word(W_SLOTS + slot).load(Ordering::Acquire)
    }

    /// Worker: claim a free slot for `id`
    pub fn claim_slot(&self, id: u64) -> Option<usize> {
        (0..SLOTS).find(|&s| {
            self.word(W_SLOTS + s).compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire).is_ok()
        })
    }

    /// Worker: give a slot back unused (the render failed or was cancelled)
    pub fn release_slot(&self, slot: usize) {
        self.word(W_SLOTS + slot).store(0, Ordering::Release);
    }

    /// App: the bitmap in `slot` has been copied out
    pub fn free_slot(&self, slot: usize) {
        self.release_slot(slot)
    }

    pub fn set_running(&self, id: u64) {
        self.word(W_RUNNING).store(id, Ordering::Release);
    }

    pub fn running(&self) -> u64 {
        self.word(W_RUNNING).load(Ordering::Acquire)
    }
}

/// The bitmap arena, over a [`Shm`] of [`ARENA_BYTES`]
pub struct Arena {
    shm: Shm,
}

impl Arena {
    pub fn create() -> io::Result<Arena> {
        Ok(Arena { shm: Shm::create("folio-arena", ARENA_BYTES)? })
    }

    pub fn open(shm: Shm) -> io::Result<Arena> {
        if shm.len() < ARENA_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "arena too small"));
        }
        Ok(Arena { shm })
    }

    pub fn fd(&self) -> RawFd {
        self.shm.fd()
    }

    /// The start of `slot`
    pub fn slot_ptr(&self, slot: usize) -> *mut u8 {
        assert!(slot < SLOTS);
        // SAFETY: inside the mapping
        unsafe { self.shm.ptr().add(slot * SLOT_BYTES) }
    }

    /// The first `len` bytes of `slot`, read (the caller owns the slot per the protocol)
    ///
    /// # Safety
    /// Nobody may write the slot while the slice lives.
    pub unsafe fn slot(&self, slot: usize, len: usize) -> &[u8] {
        std::slice::from_raw_parts(self.slot_ptr(slot), len.min(SLOT_BYTES))
    }

    /// Commit the first `len` bytes of `slot` now (Linux 5.14+; elsewhere a no-op), so the
    /// render that writes them doesn't stop for thousands of page faults
    pub fn prefault(&self, slot: usize, len: usize) {
        #[cfg(target_os = "linux")]
        // SAFETY: advice on our own mapping; MADV_POPULATE_WRITE (23) only commits pages
        unsafe {
            libc::madvise(self.slot_ptr(slot) as *mut libc::c_void, len.min(SLOT_BYTES), 23);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (slot, len);
    }

    /// Return a slot's pages to the OS
    pub fn trim(&self, slot: usize) {
        self.shm.punch(slot * SLOT_BYTES, SLOT_BYTES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_sees_what_the_app_wrote_through_its_own_mapping() {
        let app = Control::create().unwrap();
        // The worker's mapping of the same memory (as after inheriting the descriptor)
        let dup = unsafe { libc::dup(app.fd()) };
        let worker = Control::open(unsafe { Shm::from_raw_fd(dup, CONTROL_BYTES) }.unwrap()).unwrap();
        assert!(!worker.is_cancelled(5));
        app.cancel(5);
        assert!(worker.is_cancelled(5));
        assert!(!worker.is_cancelled(0), "0 is never a request");
        worker.set_running(9);
        assert_eq!(app.running(), 9);
    }

    #[test]
    fn the_cancel_ring_keeps_the_last_sixteen() {
        let c = Control::create().unwrap();
        for id in 1..=40 {
            c.cancel(id);
        }
        assert!((25..=40).all(|id| c.is_cancelled(id)));
        assert!(!c.is_cancelled(24));
    }

    #[test]
    fn slots_are_claimed_once_and_freed_by_the_reader() {
        let c = Control::create().unwrap();
        let a = c.claim_slot(11).unwrap();
        let b = c.claim_slot(12).unwrap();
        assert_ne!(a, b);
        assert_eq!(c.claim_slot(13), None, "both busy");
        assert_eq!(c.slot_owner(a), 11);
        c.free_slot(a);
        assert_eq!(c.claim_slot(13), Some(a));
    }

    #[test]
    fn a_block_that_isnt_ours_is_refused() {
        let shm = Shm::create("x", CONTROL_BYTES).unwrap();
        assert!(Control::open(shm).is_err());
    }

    #[test]
    fn the_arena_is_shared_and_trims_back_to_zeros() {
        let arena = Arena::create().unwrap();
        let dup = unsafe { libc::dup(arena.fd()) };
        let other = Arena::open(unsafe { Shm::from_raw_fd(dup, ARENA_BYTES) }.unwrap()).unwrap();
        unsafe { std::ptr::write_bytes(arena.slot_ptr(1), 0xAB, 4096) };
        assert_eq!(unsafe { other.slot(1, 4) }, &[0xAB; 4]);
        other.trim(1);
        #[cfg(target_os = "linux")]
        assert_eq!(unsafe { arena.slot(1, 4) }, &[0; 4]);
    }
}
