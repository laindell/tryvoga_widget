//! Minimal RAII wrapper around Windows' built-in `winsqlite3.dll` (SQLite 3 C API).
//!
//! Uses dynamic loading via `LoadLibraryW` + `GetProcAddress` so the binary has zero
//! external C-compiler or crate dependencies on `x86_64-pc-windows-gnu`.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::marker::PhantomData;
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::config::to_wide_null;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_NULL: c_int = 5;

const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;

/// Value of `SQLITE_TRANSIENT` (`(sqlite3_destructor_type)-1`), passed as `usize`
/// to avoid constructing an invalid Rust function pointer.
const SQLITE_TRANSIENT: usize = usize::MAX;

#[repr(C)]
struct sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct sqlite3_stmt {
    _private: [u8; 0],
}

type FnOpenV2 = unsafe extern "system" fn(*const c_char, *mut *mut sqlite3, c_int, *const c_char) -> c_int;
type FnCloseV2 = unsafe extern "system" fn(*mut sqlite3) -> c_int;
type FnExec = unsafe extern "system" fn(
    *mut sqlite3,
    *const c_char,
    Option<unsafe extern "system" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
    *mut c_void,
    *mut *mut c_char,
) -> c_int;
type FnPrepareV2 = unsafe extern "system" fn(
    *mut sqlite3,
    *const c_char,
    c_int,
    *mut *mut sqlite3_stmt,
    *mut *const c_char,
) -> c_int;
type FnStep = unsafe extern "system" fn(*mut sqlite3_stmt) -> c_int;
type FnFinalize = unsafe extern "system" fn(*mut sqlite3_stmt) -> c_int;
type FnBindText = unsafe extern "system" fn(*mut sqlite3_stmt, c_int, *const c_char, c_int, usize) -> c_int;
type FnBindInt64 = unsafe extern "system" fn(*mut sqlite3_stmt, c_int, i64) -> c_int;
type FnBindNull = unsafe extern "system" fn(*mut sqlite3_stmt, c_int) -> c_int;
type FnColumnText = unsafe extern "system" fn(*mut sqlite3_stmt, c_int) -> *const u8;
type FnColumnInt64 = unsafe extern "system" fn(*mut sqlite3_stmt, c_int) -> i64;
type FnColumnType = unsafe extern "system" fn(*mut sqlite3_stmt, c_int) -> c_int;
type FnErrmsg = unsafe extern "system" fn(*mut sqlite3) -> *const c_char;
type FnChanges = unsafe extern "system" fn(*mut sqlite3) -> c_int;
type FnBusyTimeout = unsafe extern "system" fn(*mut sqlite3, c_int) -> c_int;
type FnLibversion = unsafe extern "system" fn() -> *const c_char;

struct SqliteApi {
    open_v2: FnOpenV2,
    close_v2: FnCloseV2,
    exec: FnExec,
    prepare_v2: FnPrepareV2,
    step: FnStep,
    finalize: FnFinalize,
    bind_text: FnBindText,
    bind_int64: FnBindInt64,
    bind_null: FnBindNull,
    column_text: FnColumnText,
    column_int64: FnColumnInt64,
    column_type: FnColumnType,
    errmsg: FnErrmsg,
    changes: FnChanges,
    busy_timeout: FnBusyTimeout,
    libversion: FnLibversion,
}

// Function pointers into a loaded system DLL are safe to share across threads.
unsafe impl Send for SqliteApi {}
unsafe impl Sync for SqliteApi {}

unsafe fn load_sym<T: Copy>(hmod: windows::Win32::Foundation::HMODULE, name: &'static [u8]) -> Result<T, String> {
    let addr = GetProcAddress(hmod, PCSTR(name.as_ptr()))
        .ok_or_else(|| format!("Missing SQLite symbol: {}", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])))?;
    Ok(std::mem::transmute_copy(&addr))
}

fn api() -> Result<&'static SqliteApi, String> {
    static API: OnceLock<Result<SqliteApi, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let dll_name = to_wide_null("winsqlite3.dll");
        let hmod = LoadLibraryW(PCWSTR(dll_name.as_ptr()))
            .map_err(|e| format!("Failed to load winsqlite3.dll: {e}"))?;
        Ok(SqliteApi {
            open_v2: load_sym(hmod, b"sqlite3_open_v2\0")?,
            close_v2: load_sym(hmod, b"sqlite3_close_v2\0")?,
            exec: load_sym(hmod, b"sqlite3_exec\0")?,
            prepare_v2: load_sym(hmod, b"sqlite3_prepare_v2\0")?,
            step: load_sym(hmod, b"sqlite3_step\0")?,
            finalize: load_sym(hmod, b"sqlite3_finalize\0")?,
            bind_text: load_sym(hmod, b"sqlite3_bind_text\0")?,
            bind_int64: load_sym(hmod, b"sqlite3_bind_int64\0")?,
            bind_null: load_sym(hmod, b"sqlite3_bind_null\0")?,
            column_text: load_sym(hmod, b"sqlite3_column_text\0")?,
            column_int64: load_sym(hmod, b"sqlite3_column_int64\0")?,
            column_type: load_sym(hmod, b"sqlite3_column_type\0")?,
            errmsg: load_sym(hmod, b"sqlite3_errmsg\0")?,
            changes: load_sym(hmod, b"sqlite3_changes\0")?,
            busy_timeout: load_sym(hmod, b"sqlite3_busy_timeout\0")?,
            libversion: load_sym(hmod, b"sqlite3_libversion\0")?,
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepResult {
    Row,
    Done,
}

pub struct SqliteConnection {
    db: *mut sqlite3,
    api: &'static SqliteApi,
}

// Connection opened with SQLITE_OPEN_NOMUTEX; ownership transfer is safe when not shared concurrently.
unsafe impl Send for SqliteConnection {}

impl SqliteConnection {
    fn open_raw(target: &str) -> Result<Self, String> {
        let a = api()?;
        let c_target = CString::new(target).map_err(|_| "Invalid NUL byte in SQLite path".to_string())?;
        let mut db: *mut sqlite3 = ptr::null_mut();
        let rc = unsafe {
            (a.open_v2)(
                c_target.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOMUTEX,
                ptr::null(),
            )
        };
        if rc != SQLITE_OK {
            let msg = if !db.is_null() {
                let m = unsafe { read_errmsg(a, db) };
                unsafe { (a.close_v2)(db) };
                m
            } else {
                format!("sqlite3_open_v2 failed with code {rc}")
            };
            return Err(msg);
        }
        unsafe {
            let _ = (a.busy_timeout)(db, 3000);
        }
        Ok(Self { db, api: a })
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let s = path.to_string_lossy();
        Self::open_raw(&s)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        Self::open_raw(":memory:")
    }

    pub fn lib_version(&self) -> String {
        unsafe {
            let p = (self.api.libversion)();
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn execute_batch(&self, sql: &str) -> Result<(), String> {
        let c_sql = CString::new(sql).map_err(|_| "Invalid NUL byte in SQL batch".to_string())?;
        let rc = unsafe { (self.api.exec)(self.db, c_sql.as_ptr(), None, ptr::null_mut(), ptr::null_mut()) };
        if rc != SQLITE_OK {
            return Err(unsafe { read_errmsg(self.api, self.db) });
        }
        Ok(())
    }

    pub fn prepare(&self, sql: &str) -> Result<SqliteStatement<'_>, String> {
        let bytes = sql.as_bytes();
        let mut stmt: *mut sqlite3_stmt = ptr::null_mut();
        let rc = unsafe {
            (self.api.prepare_v2)(
                self.db,
                bytes.as_ptr() as *const c_char,
                bytes.len() as c_int,
                &mut stmt,
                ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return Err(unsafe { read_errmsg(self.api, self.db) });
        }
        Ok(SqliteStatement {
            stmt,
            conn: self,
            _marker: PhantomData,
        })
    }

    pub fn changes(&self) -> usize {
        let n = unsafe { (self.api.changes)(self.db) };
        n.max(0) as usize
    }
}

impl Drop for SqliteConnection {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe {
                let _ = (self.api.close_v2)(self.db);
            }
            self.db = ptr::null_mut();
        }
    }
}

unsafe fn read_errmsg(a: &SqliteApi, db: *mut sqlite3) -> String {
    let p = (a.errmsg)(db);
    if p.is_null() {
        "SQLite error".to_string()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

pub struct SqliteStatement<'conn> {
    stmt: *mut sqlite3_stmt,
    conn: &'conn SqliteConnection,
    _marker: PhantomData<&'conn SqliteConnection>,
}

impl<'conn> SqliteStatement<'conn> {
    pub fn bind_text(&mut self, index: usize, value: &str) -> Result<(), String> {
        let rc = unsafe {
            (self.conn.api.bind_text)(
                self.stmt,
                index as c_int,
                value.as_ptr() as *const c_char,
                value.len() as c_int,
                SQLITE_TRANSIENT,
            )
        };
        if rc != SQLITE_OK {
            return Err(unsafe { read_errmsg(self.conn.api, self.conn.db) });
        }
        Ok(())
    }

    pub fn bind_opt_text(&mut self, index: usize, value: Option<&str>) -> Result<(), String> {
        match value {
            Some(v) => self.bind_text(index, v),
            None => {
                let rc = unsafe { (self.conn.api.bind_null)(self.stmt, index as c_int) };
                if rc != SQLITE_OK {
                    return Err(unsafe { read_errmsg(self.conn.api, self.conn.db) });
                }
                Ok(())
            }
        }
    }

    pub fn bind_i64(&mut self, index: usize, value: i64) -> Result<(), String> {
        let rc = unsafe { (self.conn.api.bind_int64)(self.stmt, index as c_int, value) };
        if rc != SQLITE_OK {
            return Err(unsafe { read_errmsg(self.conn.api, self.conn.db) });
        }
        Ok(())
    }

    pub fn bind_opt_i64(&mut self, index: usize, value: Option<i64>) -> Result<(), String> {
        match value {
            Some(v) => self.bind_i64(index, v),
            None => {
                let rc = unsafe { (self.conn.api.bind_null)(self.stmt, index as c_int) };
                if rc != SQLITE_OK {
                    return Err(unsafe { read_errmsg(self.conn.api, self.conn.db) });
                }
                Ok(())
            }
        }
    }

    pub fn step(&mut self) -> Result<StepResult, String> {
        let rc = unsafe { (self.conn.api.step)(self.stmt) };
        match rc {
            SQLITE_ROW => Ok(StepResult::Row),
            SQLITE_DONE => Ok(StepResult::Done),
            _ => Err(unsafe { read_errmsg(self.conn.api, self.conn.db) }),
        }
    }

    pub fn column_is_null(&self, col: usize) -> bool {
        unsafe { (self.conn.api.column_type)(self.stmt, col as c_int) == SQLITE_NULL }
    }

    pub fn column_text(&self, col: usize) -> String {
        if self.column_is_null(col) {
            return String::new();
        }
        unsafe {
            let p = (self.conn.api.column_text)(self.stmt, col as c_int);
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned()
            }
        }
    }

    pub fn column_opt_text(&self, col: usize) -> Option<String> {
        if self.column_is_null(col) {
            return None;
        }
        Some(self.column_text(col))
    }

    pub fn column_i64(&self, col: usize) -> i64 {
        if self.column_is_null(col) {
            return 0;
        }
        unsafe { (self.conn.api.column_int64)(self.stmt, col as c_int) }
    }

    pub fn column_opt_i64(&self, col: usize) -> Option<i64> {
        if self.column_is_null(col) {
            return None;
        }
        Some(self.column_i64(col))
    }
}

impl Drop for SqliteStatement<'_> {
    fn drop(&mut self) {
        if !self.stmt.is_null() {
            unsafe {
                let _ = (self.conn.api.finalize)(self.stmt);
            }
            self.stmt = ptr::null_mut();
        }
    }
}
