//! The radio, operated through libhamlib, which is loaded at run time.
//!
//! Hamlib calls block and may hang with the serial port, so one thread owns the
//! radio and everybody else waits for its answer for a limited time.
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_long, c_uint, c_void};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Frequency,
    SetFrequency(u64),
    Ptt,
    SetPtt(u8),
    /// One of the `MODE_` bits.
    Mode,
    Split,
}

pub const MODE_USB: u64 = 1 << 2;
pub const MODE_PKTUSB: u64 = 1 << 11;

pub fn mode_name(mode: u64) -> String {
    const NAMES: [&str; 13] = [
        "AM", "CW", "USB", "LSB", "RTTY", "FM", "WFM", "CWR", "RTTYR", "AMS", "PKTLSB", "PKTUSB",
        "PKTFM",
    ];
    NAMES
        .iter()
        .enumerate()
        .find(|(bit, _)| mode == 1 << bit)
        .map_or_else(|| format!("mode {mode:#x}"), |(_, name)| (*name).into())
}

pub trait Radio {
    /// The value read, or 0 for a command.
    fn run(&mut self, op: Op) -> io::Result<u64>;
}

struct Job {
    op: Op,
    deadline: Instant,
    reply: Sender<io::Result<u64>>,
}

/// The thread that owns the radio.
pub struct Link {
    jobs: Option<Sender<Job>>,
    ended: Mutex<Receiver<()>>,
    wait: Duration,
}

impl Link {
    pub fn new<R: Radio>(radio: impl FnOnce() -> R + Send + 'static, wait: Duration) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (running, ended) = mpsc::channel();
        thread::spawn(move || {
            let mut radio = radio();
            for job in queue {
                // Nobody waits for a late answer any more, and keying or tuning
                // late would be wrong. Releasing PTT never is.
                if Instant::now() > job.deadline && job.op != Op::SetPtt(0) {
                    continue;
                }
                let _ = job.reply.send(radio.run(job.op));
            }
            drop(radio);
            drop(running);
        });
        Self {
            jobs: Some(jobs),
            ended: Mutex::new(ended),
            wait,
        }
    }

    pub fn call(&self, op: Op) -> io::Result<u64> {
        let (reply, answer) = mpsc::channel();
        let job = Job {
            op,
            deadline: Instant::now() + self.wait,
            reply,
        };
        let gone = || io::Error::other("the radio thread has ended");
        self.jobs
            .as_ref()
            .ok_or_else(gone)?
            .send(job)
            .map_err(|_| gone())?;
        match answer.recv_timeout(self.wait) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the radio did not answer in time",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }
}

impl Drop for Link {
    /// Close the port before a restarted server opens it, unless Hamlib hangs.
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Ok(ended) = self.ended.lock() {
            let _ = ended.recv_timeout(Duration::from_secs(3));
        }
    }
}

type Handle = NonNull<c_void>;
type Status = c_int;

const CURRENT_VFO: c_uint = 1 << 29;
const EIO: Status = -6;
const EINTERNAL: Status = -7;
/// Failures in a row after which the port is opened again.
const MAX_FAILURES: u32 = 3;

/// The functions used, as declared in `hamlib/rig.h` of 4.x. `rig_set_freq` and
/// `rig_get_freq` of newer versions take the caller's name as a last argument;
/// older ones ignore it.
struct Library {
    init: unsafe extern "C" fn(c_uint) -> *mut c_void,
    open: unsafe extern "C" fn(Handle) -> Status,
    close: unsafe extern "C" fn(Handle) -> Status,
    cleanup: unsafe extern "C" fn(Handle) -> Status,
    token_lookup: unsafe extern "C" fn(Handle, *const c_char) -> c_long,
    set_conf: unsafe extern "C" fn(Handle, c_long, *const c_char) -> Status,
    set_freq: unsafe extern "C" fn(Handle, c_uint, c_double, *const c_char) -> Status,
    get_freq: unsafe extern "C" fn(Handle, c_uint, *mut c_double, *const c_char) -> Status,
    set_ptt: unsafe extern "C" fn(Handle, c_uint, c_int) -> Status,
    get_ptt: unsafe extern "C" fn(Handle, c_uint, *mut c_int) -> Status,
    get_mode: unsafe extern "C" fn(Handle, c_uint, *mut u64, *mut c_long) -> Status,
    get_split: unsafe extern "C" fn(Handle, c_uint, *mut c_int, *mut c_uint) -> Status,
    error: unsafe extern "C" fn(Status) -> *const c_char,
}

impl Library {
    #[allow(clippy::missing_transmute_annotations)] // The fields give the types.
    fn load(path: &Path) -> io::Result<Self> {
        let module = os::open(path)
            .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
        macro_rules! function {
            ($name:literal) => {{
                let address = os::symbol(module, $name).ok_or_else(|| {
                    io::Error::other(format!("{}: no {:?}", path.display(), $name))
                })?;
                // SAFETY: the type of the field is the C declaration.
                unsafe { std::mem::transmute(address) }
            }};
        }
        let set_debug: unsafe extern "C" fn(c_int) = function!(c"rig_set_debug");
        // SAFETY: 0 is RIG_DEBUG_NONE.
        unsafe { set_debug(0) };
        Ok(Self {
            init: function!(c"rig_init"),
            open: function!(c"rig_open"),
            close: function!(c"rig_close"),
            cleanup: function!(c"rig_cleanup"),
            token_lookup: function!(c"rig_token_lookup"),
            set_conf: function!(c"rig_set_conf"),
            set_freq: function!(c"rig_set_freq"),
            get_freq: function!(c"rig_get_freq"),
            set_ptt: function!(c"rig_set_ptt"),
            get_ptt: function!(c"rig_get_ptt"),
            get_mode: function!(c"rig_get_mode"),
            get_split: function!(c"rig_get_split_vfo"),
            error: function!(c"rigerror"),
        })
    }

    fn check(&self, what: &str, status: Status) -> io::Result<()> {
        if status >= 0 {
            return Ok(());
        }
        // SAFETY: rigerror returns a static string.
        let text = unsafe {
            let text = (self.error)(status);
            if text.is_null() {
                String::new()
            } else {
                CStr::from_ptr(text).to_string_lossy().into_owned()
            }
        };
        let text = text.lines().next().unwrap_or("").trim();
        Err(io::Error::other(format!(
            "Hamlib {what}: {text} ({status})"
        )))
    }
}

/// How to reach the radio: a Hamlib model number and its configuration values.
pub struct Settings {
    pub model: u32,
    pub conf: Vec<(CString, CString)>,
}

pub struct Hamlib {
    library: Library,
    settings: Settings,
    rig: Option<Handle>,
    failures: u32,
}

/// The library is found now; the port is opened by the first command.
pub fn connect(path: Option<&str>, settings: Settings, wait: Duration) -> io::Result<Link> {
    let library = Library::load(&library_path(path)?)?;
    Ok(Link::new(
        move || Hamlib {
            library,
            settings,
            rig: None,
            failures: 0,
        },
        wait,
    ))
}

/// Every radio the library supports: model number, maker and name.
#[allow(clippy::missing_transmute_annotations)]
pub fn models(path: Option<&str>) -> io::Result<Vec<(u32, String, String)>> {
    const MAKER: c_int = 1;
    const MODEL: c_int = 2;
    unsafe extern "C" fn collect(model: c_uint, list: *mut c_void) -> c_int {
        // SAFETY: `list` is the vector below, alive during the iteration.
        unsafe { (*list.cast::<Vec<u32>>()).push(model) };
        1
    }
    type Collect = unsafe extern "C" fn(c_uint, *mut c_void) -> c_int;
    let path = library_path(path)?;
    let (load_all, for_each, text): (
        unsafe extern "C" fn() -> Status,
        unsafe extern "C" fn(Collect, *mut c_void) -> Status,
        unsafe extern "C" fn(c_uint, c_int) -> *const c_char,
    );
    let library = Library::load(&path)?;
    let module = os::open(&path)?;
    let symbol = |name| {
        os::symbol(module, name)
            .ok_or_else(|| io::Error::other(format!("{}: no {name:?}", path.display())))
    };
    // SAFETY: the C declarations in hamlib/rig.h.
    unsafe {
        load_all = std::mem::transmute(symbol(c"rig_load_all_backends")?);
        for_each = std::mem::transmute(symbol(c"rig_list_foreach_model")?);
        text = std::mem::transmute(symbol(c"rig_get_caps_cptr")?);
    }
    let mut numbers: Vec<u32> = Vec::new();
    library.check("list", unsafe { load_all() })?;
    library.check("list", unsafe {
        for_each(collect, (&raw mut numbers).cast())
    })?;
    let caption = |number, which| {
        let text = unsafe { text(number, which) };
        if text.is_null() {
            return String::new();
        }
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        text.replace(['\t', '\r', '\n'], " ").trim().to_string()
    };
    let mut models: Vec<_> = numbers
        .into_iter()
        .map(|number| (number, caption(number, MAKER), caption(number, MODEL)))
        .collect();
    models.sort_by_key(|(_, maker, name)| (maker.to_lowercase(), name.to_lowercase()));
    Ok(models)
}

/// The configured file, or the library beside the server, or the system's.
fn library_path(path: Option<&str>) -> io::Result<PathBuf> {
    if let Some(path) = path {
        return std::path::absolute(path);
    }
    let name = if cfg!(windows) {
        "libhamlib-4.dll"
    } else {
        "libhamlib.so.4"
    };
    let beside = std::env::current_exe()?.with_file_name(name);
    Ok(if beside.exists() { beside } else { name.into() })
}

impl Hamlib {
    fn opened(&mut self) -> io::Result<Handle> {
        if let Some(rig) = self.rig {
            return Ok(rig);
        }
        let library = &self.library;
        // SAFETY: the handle is used by this thread only, until `cleanup`.
        let rig =
            NonNull::new(unsafe { (library.init)(self.settings.model) }).ok_or_else(|| {
                let model = self.settings.model;
                io::Error::other(format!("Hamlib does not know rig_model={model}"))
            })?;
        let open = || {
            for (name, value) in &self.settings.conf {
                // SAFETY: both are NUL-terminated and copied by Hamlib.
                let status = unsafe {
                    let token = (library.token_lookup)(rig, name.as_ptr());
                    (library.set_conf)(rig, token, value.as_ptr())
                };
                library.check(&format!("setting {}", name.to_string_lossy()), status)?;
            }
            library.check("open", unsafe { (library.open)(rig) })
        };
        if let Err(error) = open() {
            unsafe { (library.cleanup)(rig) };
            return Err(error);
        }
        self.failures = 0;
        self.rig = Some(rig);
        Ok(rig)
    }

    fn close(&mut self) {
        if let Some(rig) = self.rig.take() {
            unsafe {
                (self.library.close)(rig);
                (self.library.cleanup)(rig);
            }
        }
    }
}

impl Radio for Hamlib {
    fn run(&mut self, op: Op) -> io::Result<u64> {
        let rig = self.opened()?;
        let library = &self.library;
        let mut value = 0;
        let (what, status) = match op {
            Op::Frequency => {
                let mut hz = 0.0;
                let status =
                    unsafe { (library.get_freq)(rig, CURRENT_VFO, &raw mut hz, c"ft8".as_ptr()) };
                value = hz.round() as u64;
                ("reading the frequency", status)
            }
            Op::SetFrequency(hz) => ("setting the frequency", unsafe {
                (library.set_freq)(rig, CURRENT_VFO, hz as f64, c"ft8".as_ptr())
            }),
            Op::Ptt => {
                let mut ptt = 0;
                let status = unsafe { (library.get_ptt)(rig, CURRENT_VFO, &raw mut ptt) };
                value = u64::from(ptt != 0);
                ("reading PTT", status)
            }
            Op::SetPtt(mode) => ("setting PTT", unsafe {
                (library.set_ptt)(rig, CURRENT_VFO, c_int::from(mode))
            }),
            Op::Mode => {
                let mut width = 0;
                let status =
                    unsafe { (library.get_mode)(rig, CURRENT_VFO, &raw mut value, &raw mut width) };
                ("reading the mode", status)
            }
            Op::Split => {
                let (mut split, mut tx_vfo) = (0, 0);
                let status = unsafe {
                    (library.get_split)(rig, CURRENT_VFO, &raw mut split, &raw mut tx_vfo)
                };
                value = u64::from(split != 0);
                ("reading split", status)
            }
        };
        let result = library.check(what, status);
        if result.is_ok() {
            self.failures = 0;
        } else {
            self.failures += 1;
            // The USB cable was pulled, or the radio stays silent.
            if matches!(status, EIO | EINTERNAL) || self.failures >= MAX_FAILURES {
                self.close();
            }
        }
        result.map(|()| value)
    }
}

impl Drop for Hamlib {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: NonNull<c_void>, name: *const c_char) -> *mut c_void;
    }

    pub fn open(path: &Path) -> io::Result<NonNull<c_void>> {
        /// Look for the DLLs it needs in its own folder.
        const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 8;
        let flags = if path.is_absolute() {
            LOAD_WITH_ALTERED_SEARCH_PATH
        } else {
            0
        };
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        NonNull::new(unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), flags) })
            .ok_or_else(io::Error::last_os_error)
    }

    pub fn symbol(module: NonNull<c_void>, name: &CStr) -> Option<NonNull<c_void>> {
        NonNull::new(unsafe { GetProcAddress(module, name.as_ptr()) })
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    pub fn open(path: &Path) -> io::Result<NonNull<c_void>> {
        const RTLD_NOW: c_int = 2;
        let name = CString::new(path.as_os_str().as_bytes())?;
        NonNull::new(unsafe { dlopen(name.as_ptr(), RTLD_NOW) }).ok_or_else(|| {
            let text = unsafe {
                let text = dlerror();
                if text.is_null() {
                    "cannot be loaded".into()
                } else {
                    CStr::from_ptr(text).to_string_lossy().into_owned()
                }
            };
            io::Error::other(text)
        })
    }

    pub fn symbol(module: NonNull<c_void>, name: &CStr) -> Option<NonNull<c_void>> {
        NonNull::new(unsafe { dlsym(module.as_ptr(), name.as_ptr()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Answers a frequency request after that many milliseconds.
    struct Slow(Arc<Mutex<Vec<Op>>>);

    impl Radio for Slow {
        fn run(&mut self, op: Op) -> io::Result<u64> {
            self.0.lock().unwrap().push(op);
            if op == Op::Frequency {
                thread::sleep(Duration::from_millis(400));
            }
            Ok(0)
        }
    }

    #[test]
    fn a_hanging_radio_releases_its_callers_and_ptt_last() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&log);
        let link = Link::new(move || Slow(shared), Duration::from_millis(50));
        let start = Instant::now();
        for op in [Op::Frequency, Op::SetPtt(3), Op::SetPtt(0)] {
            let error = link.call(op).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert!(start.elapsed() < Duration::from_millis(350));
        // The late key-down is dropped, the release is not.
        drop(link);
        assert_eq!(*log.lock().unwrap(), [Op::Frequency, Op::SetPtt(0)]);
    }

    #[test]
    fn modes_are_named_as_hamlib_does() {
        assert_eq!(mode_name(MODE_USB), "USB");
        assert_eq!(mode_name(MODE_PKTUSB), "PKTUSB");
        assert_eq!(mode_name(1 << 20), "mode 0x100000");
    }
}
