//! Per-user Windows sign-in startup registration.
//!
//! Supports two built-in mechanisms with no external scripts or admin elevation:
//! - [`StartupMethod::RunKey`]: standard `HKCU\...\Run` entry (default; appears in
//!   Task Manager -> Startup apps, though Windows may delay `Run` entries behind Explorer).
//! - [`StartupMethod::TaskScheduler`]: per-user Task Scheduler `LogonTrigger` task via
//!   `ITaskService` COM (launches immediately at sign-in at normal priority and on battery,
//!   but does not appear in Task Manager -> Startup apps).

use std::ffi::OsStr;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, BSTR, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HANDLE,
    HLOCAL, INVALID_HANDLE_VALUE, RPC_E_CHANGED_MODE, VARIANT_FALSE, VARIANT_TRUE, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Console::{
    AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, ITaskService, TaskScheduler, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_RUNLEVEL_LUA, TASK_TRIGGER_LOGON,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Variant::VARIANT;

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVED_SUBKEY: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const VALUE_NAME: PCWSTR = w!("CaelestiaWin");
const LEGACY_SHORTCUT_NAME: &str = "CaelestiaWinShell.lnk";
const TASK_NAME_PREFIX: &str = "Caelestia Win - ";
const TASK_FOLDER_ROOT: &str = r"\";
const TASK_DESCRIPTION: &str = "Launch Caelestia Win desktop shell at sign-in.";
const TASK_AUTHOR: &str = "Caelestia Win";
/// Normal process priority in Task Scheduler (default is 7 = below normal).
const TASK_NORMAL_PRIORITY: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupMethod {
    /// Per-user `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` registry value.
    RunKey,
    /// Per-user Task Scheduler `LogonTrigger` task via Win32 `ITaskService` COM.
    TaskScheduler,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupStatus {
    /// Registered and enabled to launch at sign-in.
    Enabled { target: String, method: StartupMethod },
    /// Registered, but turned off externally in Windows Startup apps or Task Scheduler.
    DisabledByWindows { target: String, method: StartupMethod },
    /// Not registered in Task Scheduler or HKCU Run.
    Disabled,
}

impl StartupStatus {
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Enabled { .. })
    }

    pub fn method(&self) -> Option<StartupMethod> {
        match self {
            Self::Enabled { method, .. } | Self::DisabledByWindows { method, .. } => Some(*method),
            Self::Disabled => None,
        }
    }

    pub fn is_fast(&self) -> bool {
        self.method() == Some(StartupMethod::TaskScheduler)
    }
}

pub fn status() -> Result<StartupStatus, String> {
    let task = read_scheduled_task()?;
    let run = read_run_value().map(|raw| {
        let target = unquote_command(&raw);
        let enabled = !read_startup_approved()
            .is_some_and(|bytes| is_startup_disabled_by_windows(&bytes));
        (target, enabled)
    });
    Ok(resolve_status(task, run))
}

pub fn enable_current_exe(method: StartupMethod) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("could not locate current executable: {e}"))?;
    enable(&exe, method)
}

pub fn enable(exe: &Path, method: StartupMethod) -> Result<String, String> {
    let resolved = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let clean = strip_verbatim_prefix(&resolved);

    match method {
        StartupMethod::RunKey => {
            let prev_run = read_run_value();
            let command = quote_command(&clean);
            write_run_value(&command)?;
            // Remove any Task Scheduler task before clearing StartupApproved so a failed
            // migration never re-enables a previously Task Manager-disabled Run entry.
            if let Err(err) = delete_scheduled_task() {
                match prev_run {
                    Some(prev) => {
                        let _ = write_run_value(&prev);
                    }
                    None => {
                        let _ = delete_registry_value(RUN_SUBKEY, VALUE_NAME);
                    }
                }
                return Err(err);
            }
            // Clear any prior Task Manager override only after migration commits.
            let _ = delete_registry_value(APPROVED_SUBKEY, VALUE_NAME);
            remove_legacy_shortcut();
        }
        StartupMethod::TaskScheduler => {
            let prev_task = snapshot_scheduled_task()?;
            register_scheduled_task(&clean)?;
            // Remove any HKCU Run entry after Task Scheduler registration succeeds so Caelestia never launches twice.
            if let Err(err) = delete_registry_value(RUN_SUBKEY, VALUE_NAME) {
                match prev_task {
                    Some((prev_xml, prev_enabled)) => {
                        let _ = restore_scheduled_task(&prev_xml, prev_enabled);
                    }
                    None => {
                        let _ = delete_scheduled_task();
                    }
                }
                return Err(err);
            }
            let _ = delete_registry_value(APPROVED_SUBKEY, VALUE_NAME);
            remove_legacy_shortcut();
        }
    }
    Ok(clean)
}

pub fn disable() -> Result<(), String> {
    let task_res = delete_scheduled_task();
    let run_res = delete_registry_value(RUN_SUBKEY, VALUE_NAME);
    if run_res.is_ok() {
        let _ = delete_registry_value(APPROVED_SUBKEY, VALUE_NAME);
    }
    remove_legacy_shortcut();

    match (task_res, run_res) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(t), Ok(())) => Err(t),
        (Ok(()), Err(r)) => Err(r),
        (Err(t), Err(r)) => Err(format!("{t}; {r}")),
    }
}

pub fn set_enabled(on: bool, method: StartupMethod) -> Result<bool, String> {
    if on {
        enable_current_exe(method)?;
        Ok(true)
    } else {
        disable()?;
        Ok(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CliAction {
    Install(StartupMethod),
    Uninstall,
    Status,
}

fn parse_cli_action(args: &[String]) -> Option<Result<CliAction, String>> {
    let install = args.iter().any(|a| a == "--install-startup");
    let uninstall = args.iter().any(|a| a == "--uninstall-startup");
    let check = args.iter().any(|a| a == "--startup-status");
    if !install && !uninstall && !check {
        return None;
    }

    if (install as u8) + (uninstall as u8) + (check as u8) > 1 {
        return Some(Err(
            "Pass only one of --install-startup, --uninstall-startup, or --startup-status.".into(),
        ));
    }

    let fast = args.iter().any(|a| a == "--fast" || a == "--task-scheduler");
    if fast && !install {
        return Some(Err(
            "--fast / --task-scheduler can only be passed together with --install-startup.".into(),
        ));
    }

    if install {
        let method = if fast {
            StartupMethod::TaskScheduler
        } else {
            StartupMethod::RunKey
        };
        Some(Ok(CliAction::Install(method)))
    } else if uninstall {
        Some(Ok(CliAction::Uninstall))
    } else {
        Some(Ok(CliAction::Status))
    }
}

/// Handles `--install-startup [--fast|--task-scheduler]`, `--uninstall-startup`,
/// and `--startup-status` CLI flags. Returns `None` if no startup flag was passed.
pub fn handle_cli(args: &[String]) -> Option<Result<(), String>> {
    let action = parse_cli_action(args)?;

    // Release builds use the Windows GUI subsystem; attach to the parent console
    // only when stdout isn't already redirected to a pipe or file.
    unsafe {
        let has_stdout = GetStdHandle(STD_OUTPUT_HANDLE)
            .ok()
            .is_some_and(|h| !h.is_invalid() && h != INVALID_HANDLE_VALUE && !h.0.is_null());
        if !has_stdout {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    let action = match action {
        Ok(a) => a,
        Err(err) => return Some(Err(err)),
    };

    match action {
        CliAction::Install(method) => Some(enable_current_exe(method).map(|path| match method {
            StartupMethod::RunKey => {
                write_stdout(&format!("Enabled automatic startup at sign-in for {path}"));
            }
            StartupMethod::TaskScheduler => {
                write_stdout(&format!(
                    "Enabled fast Task Scheduler startup at sign-in for {path}"
                ));
            }
        })),
        CliAction::Uninstall => Some(disable().map(|()| {
            write_stdout("Caelestia startup is disabled for this account.");
        })),
        CliAction::Status => {
            let st = match status() {
                Ok(st) => st,
                Err(err) => {
                    return Some(Err(format!(
                        "could not verify Task Scheduler startup status: {err}"
                    )));
                }
            };
            match st {
                StartupStatus::Enabled {
                    target,
                    method: StartupMethod::TaskScheduler,
                } => {
                    write_stdout(&format!(
                        "Caelestia startup is enabled (Task Scheduler): {target}"
                    ));
                }
                StartupStatus::Enabled {
                    target,
                    method: StartupMethod::RunKey,
                } => {
                    write_stdout(&format!(
                        "Caelestia startup is enabled (HKCU Run): {target}"
                    ));
                }
                StartupStatus::DisabledByWindows {
                    target,
                    method: StartupMethod::TaskScheduler,
                } => {
                    write_stdout(&format!(
                        "Caelestia startup is registered in Task Scheduler ({target}), but disabled."
                    ));
                    write_stdout(
                        "Run --install-startup --fast or re-enable the task in Task Scheduler.",
                    );
                }
                StartupStatus::DisabledByWindows {
                    target,
                    method: StartupMethod::RunKey,
                } => {
                    write_stdout(&format!(
                        "Caelestia startup is registered ({target}), but disabled in Windows Startup apps."
                    ));
                    write_stdout(
                        "Run --install-startup or re-enable Caelestia Win in Task Manager -> Startup apps.",
                    );
                }
                StartupStatus::Disabled => {
                    write_stdout("Caelestia startup is not installed.");
                }
            }
            Some(Ok(()))
        }
    }
}

fn resolve_status(
    task: Option<(String, bool)>,
    run: Option<(String, bool)>,
) -> StartupStatus {
    if let Some((target, true)) = task {
        return StartupStatus::Enabled {
            target,
            method: StartupMethod::TaskScheduler,
        };
    }
    if let Some((target, true)) = run {
        return StartupStatus::Enabled {
            target,
            method: StartupMethod::RunKey,
        };
    }
    if let Some((target, false)) = task {
        return StartupStatus::DisabledByWindows {
            target,
            method: StartupMethod::TaskScheduler,
        };
    }
    if let Some((target, false)) = run {
        return StartupStatus::DisabledByWindows {
            target,
            method: StartupMethod::RunKey,
        };
    }
    StartupStatus::Disabled
}

fn task_name_for_sid(sid: &str) -> String {
    format!("{TASK_NAME_PREFIX}{sid}")
}

fn working_dir_for_exe(exe_path: &str) -> Option<String> {
    Path::new(exe_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
}

fn is_task_not_found_hr(code: HRESULT) -> bool {
    code == ERROR_FILE_NOT_FOUND.to_hresult() || code == ERROR_PATH_NOT_FOUND.to_hresult()
}

fn logon_trigger_matches_user(trigger_user: &str, user_sid: &str) -> bool {
    let trimmed = trigger_user.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(user_sid) {
        return true;
    }
    // Reject triggers explicitly scoped to another SID, while still accepting legacy
    // DOMAIN\User triggers inside this user's own "Caelestia Win - <SID>" task.
    !trimmed.to_ascii_uppercase().starts_with("S-1-")
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Thread already initialized COM in another apartment (e.g. UI STA); reuse it.
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(format!("could not initialize COM for Task Scheduler ({hr})"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn with_task_service<T>(f: impl FnOnce(&ITaskService) -> Result<T, String>) -> Result<T, String> {
    let _com = ComGuard::init()?;
    let service: ITaskService = unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("could not create Task Scheduler COM service ({e})"))?;
    let empty = VARIANT::default();
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }
        .map_err(|e| format!("could not connect to Windows Task Scheduler ({e})"))?;
    f(&service)
}

fn current_user_sid() -> Result<String, String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|e| format!("could not open current process token ({e})"))?;

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let _token_guard = HandleGuard(token);

    let mut needed: u32 = 0;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err("could not query current user token length".into());
    }

    let mut buf = vec![0u64; (needed as usize).div_ceil(std::mem::size_of::<u64>())];
    let buf_bytes = (buf.len() * std::mem::size_of::<u64>()) as u32;
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            buf_bytes,
            &mut needed,
        )
    }
    .map_err(|e| format!("could not read current user SID from token ({e})"))?;

    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_ptr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_ptr) }
        .map_err(|e| format!("could not format current user SID ({e})"))?;

    struct LocalMemGuard(PWSTR);
    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0.0.cast())));
                }
            }
        }
    }
    let _sid_guard = LocalMemGuard(sid_ptr);

    let sid = unsafe { sid_ptr.to_string() }
        .map_err(|e| format!("could not decode current user SID ({e})"))?;
    if sid.is_empty() {
        return Err("current user SID was empty".into());
    }
    Ok(sid)
}

fn register_scheduled_task(exe_path: &str) -> Result<(), String> {
    let sid = current_user_sid()?;
    let task_name = task_name_for_sid(&sid);
    register_scheduled_task_named(&task_name, &sid, exe_path)
}

fn register_scheduled_task_named(
    task_name: &str,
    user_sid: &str,
    exe_path: &str,
) -> Result<(), String> {
    with_task_service(|service| unsafe {
        let folder = service
            .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
            .map_err(|e| format!("could not open Task Scheduler root folder ({e})"))?;
        let def = service
            .NewTask(0)
            .map_err(|e| format!("could not create Task Scheduler task definition ({e})"))?;

        let reg_info = def
            .RegistrationInfo()
            .map_err(|e| format!("could not access task registration info ({e})"))?;
        reg_info
            .SetAuthor(&BSTR::from(TASK_AUTHOR))
            .map_err(|e| format!("could not set task author ({e})"))?;
        reg_info
            .SetDescription(&BSTR::from(TASK_DESCRIPTION))
            .map_err(|e| format!("could not set task description ({e})"))?;

        let user_bstr = BSTR::from(user_sid);
        let principal = def
            .Principal()
            .map_err(|e| format!("could not access task principal ({e})"))?;
        principal
            .SetUserId(&user_bstr)
            .map_err(|e| format!("could not set task principal user ({e})"))?;
        principal
            .SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)
            .map_err(|e| format!("could not set task logon type ({e})"))?;
        principal
            .SetRunLevel(TASK_RUNLEVEL_LUA)
            .map_err(|e| format!("could not set task run level ({e})"))?;

        let triggers = def
            .Triggers()
            .map_err(|e| format!("could not access task triggers ({e})"))?;
        let trigger = triggers
            .Create(TASK_TRIGGER_LOGON)
            .map_err(|e| format!("could not create logon trigger ({e})"))?;
        let logon_trigger: ILogonTrigger = trigger
            .cast()
            .map_err(|e| format!("could not cast logon trigger ({e})"))?;
        logon_trigger
            .SetId(&BSTR::from("LogonTrigger"))
            .map_err(|e| format!("could not set logon trigger id ({e})"))?;
        logon_trigger
            .SetUserId(&user_bstr)
            .map_err(|e| format!("could not set logon trigger user ({e})"))?;
        logon_trigger
            .SetEnabled(VARIANT_TRUE)
            .map_err(|e| format!("could not enable logon trigger ({e})"))?;

        let settings = def
            .Settings()
            .map_err(|e| format!("could not access task settings ({e})"))?;
        settings
            .SetEnabled(VARIANT_TRUE)
            .map_err(|e| format!("could not enable task settings ({e})"))?;
        settings
            .SetDisallowStartIfOnBatteries(VARIANT_FALSE)
            .map_err(|e| format!("could not allow task on battery ({e})"))?;
        settings
            .SetStopIfGoingOnBatteries(VARIANT_FALSE)
            .map_err(|e| format!("could not disable battery stop ({e})"))?;
        settings
            .SetStartWhenAvailable(VARIANT_TRUE)
            .map_err(|e| format!("could not set start-when-available ({e})"))?;
        settings
            .SetExecutionTimeLimit(&BSTR::from("PT0S"))
            .map_err(|e| format!("could not clear task execution time limit ({e})"))?;
        settings
            .SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)
            .map_err(|e| format!("could not set multiple-instances policy ({e})"))?;
        settings
            .SetPriority(TASK_NORMAL_PRIORITY)
            .map_err(|e| format!("could not set task priority ({e})"))?;

        let actions = def
            .Actions()
            .map_err(|e| format!("could not access task actions ({e})"))?;
        let action = actions
            .Create(TASK_ACTION_EXEC)
            .map_err(|e| format!("could not create exec action ({e})"))?;
        let exec_action: IExecAction = action
            .cast()
            .map_err(|e| format!("could not cast exec action ({e})"))?;
        exec_action
            .SetPath(&BSTR::from(exe_path))
            .map_err(|e| format!("could not set exec action path ({e})"))?;
        if let Some(work_dir) = working_dir_for_exe(exe_path) {
            exec_action
                .SetWorkingDirectory(&BSTR::from(work_dir))
                .map_err(|e| format!("could not set exec action working directory ({e})"))?;
        }

        let empty = VARIANT::default();
        folder
            .RegisterTaskDefinition(
                &BSTR::from(task_name),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &empty,
                &empty,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &empty,
            )
            .map_err(|e| format!("could not register Task Scheduler startup task ({e})"))?;
        Ok(())
    })
}

fn snapshot_scheduled_task() -> Result<Option<(String, bool)>, String> {
    let sid = current_user_sid()?;
    let task_name = task_name_for_sid(&sid);
    snapshot_scheduled_task_named(&task_name)
}

fn snapshot_scheduled_task_named(task_name: &str) -> Result<Option<(String, bool)>, String> {
    with_task_service(|service| unsafe {
        let folder = service
            .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
            .map_err(|e| format!("could not open Task Scheduler root folder ({e})"))?;
        let task = match folder.GetTask(&BSTR::from(task_name)) {
            Ok(task) => task,
            Err(e) if is_task_not_found_hr(e.code()) => return Ok(None),
            Err(e) => return Err(format!("could not read Task Scheduler startup task ({e})")),
        };
        let enabled = task
            .Enabled()
            .map_err(|e| format!("could not read Task Scheduler task enabled state ({e})"))?
            != VARIANT_FALSE;
        let xml = task
            .Xml()
            .map_err(|e| format!("could not export Task Scheduler task XML ({e})"))?;
        Ok(Some((xml.to_string(), enabled)))
    })
}

fn restore_scheduled_task(xml: &str, enabled: bool) -> Result<(), String> {
    let sid = current_user_sid()?;
    let task_name = task_name_for_sid(&sid);
    restore_scheduled_task_named(&task_name, xml, enabled)
}

fn restore_scheduled_task_named(task_name: &str, xml: &str, enabled: bool) -> Result<(), String> {
    with_task_service(|service| unsafe {
        let folder = service
            .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
            .map_err(|e| format!("could not open Task Scheduler root folder ({e})"))?;
        let empty = VARIANT::default();
        let task = folder
            .RegisterTask(
                &BSTR::from(task_name),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &empty,
                &empty,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &empty,
            )
            .map_err(|e| format!("could not restore Task Scheduler startup task ({e})"))?;
        task.SetEnabled(if enabled { VARIANT_TRUE } else { VARIANT_FALSE })
            .map_err(|e| format!("could not restore Task Scheduler task enabled state ({e})"))?;
        Ok(())
    })
}

fn read_scheduled_task() -> Result<Option<(String, bool)>, String> {
    let sid = current_user_sid()?;
    let task_name = task_name_for_sid(&sid);
    read_scheduled_task_named(&task_name, &sid)
}

fn read_scheduled_task_named(
    task_name: &str,
    user_sid: &str,
) -> Result<Option<(String, bool)>, String> {
    with_task_service(|service| unsafe {
        let folder = service
            .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
            .map_err(|e| format!("could not open Task Scheduler root folder ({e})"))?;
        let task = match folder.GetTask(&BSTR::from(task_name)) {
            Ok(task) => task,
            Err(e) if is_task_not_found_hr(e.code()) => return Ok(None),
            Err(e) => return Err(format!("could not read Task Scheduler startup task ({e})")),
        };

        let task_enabled = task
            .Enabled()
            .map_err(|e| format!("could not read Task Scheduler task enabled state ({e})"))?
            != VARIANT_FALSE;

        let def = task
            .Definition()
            .map_err(|e| format!("could not read Task Scheduler task definition ({e})"))?;

        let mut has_active_logon_trigger = false;
        if let Ok(triggers) = def.Triggers() {
            let mut count: i32 = 0;
            if triggers.Count(&mut count).is_ok() {
                for idx in 1..=count {
                    let Ok(trigger) = triggers.get_Item(idx) else {
                        continue;
                    };
                    let mut kind = TASK_TRIGGER_LOGON;
                    if trigger.Type(&mut kind).is_err() || kind != TASK_TRIGGER_LOGON {
                        continue;
                    }
                    let mut trig_enabled = VARIANT_FALSE;
                    if trigger.Enabled(&mut trig_enabled).is_err() || trig_enabled == VARIANT_FALSE
                    {
                        continue;
                    }
                    let Ok(logon) = trigger.cast::<ILogonTrigger>() else {
                        continue;
                    };
                    let mut trig_user = BSTR::new();
                    if logon.UserId(&mut trig_user).is_ok()
                        && logon_trigger_matches_user(&trig_user.to_string(), user_sid)
                    {
                        has_active_logon_trigger = true;
                        break;
                    }
                }
            }
        }

        let mut target = String::new();
        if let Ok(actions) = def.Actions() {
            let mut count: i32 = 0;
            if actions.Count(&mut count).is_ok() {
                for idx in 1..=count {
                    let Ok(action) = actions.get_Item(idx) else {
                        continue;
                    };
                    let mut kind = TASK_ACTION_EXEC;
                    if action.Type(&mut kind).is_ok() && kind == TASK_ACTION_EXEC {
                        if let Ok(exec) = action.cast::<IExecAction>() {
                            let mut path = BSTR::new();
                            if exec.Path(&mut path).is_ok() {
                                target = unquote_command(&path.to_string());
                                break;
                            }
                        }
                    }
                }
            }
        }
        Ok(Some((target, task_enabled && has_active_logon_trigger)))
    })
}

fn delete_scheduled_task() -> Result<(), String> {
    let sid = current_user_sid()?;
    let task_name = task_name_for_sid(&sid);
    delete_scheduled_task_named(&task_name)
}

fn delete_scheduled_task_named(task_name: &str) -> Result<(), String> {
    with_task_service(|service| unsafe {
        let folder = service
            .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
            .map_err(|e| format!("could not open Task Scheduler root folder ({e})"))?;
        match folder.DeleteTask(&BSTR::from(task_name), 0) {
            Ok(()) => Ok(()),
            Err(e) if is_task_not_found_hr(e.code()) => Ok(()),
            Err(e) => Err(format!("could not delete Task Scheduler startup task ({e})")),
        }
    })
}

fn write_stdout(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.into_owned()
    }
}

fn quote_command(path: &str) -> String {
    format!("\"{}\"", path.trim_matches('"'))
}

fn unquote_command(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    trimmed.to_string()
}

/// Windows StartupApproved\Run stores a 12-byte REG_BINARY where an odd first byte
/// (bit 0 set, e.g. 0x03 or 0x07) means the user disabled the entry in Task Manager.
fn is_startup_disabled_by_windows(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|&b| (b & 1) == 1)
}

fn read_run_value() -> Option<String> {
    let mut bytes_needed: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes_needed),
        )
    };
    if status != ERROR_SUCCESS || bytes_needed < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes_needed as usize).div_ceil(2)];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn read_startup_approved() -> Option<Vec<u8>> {
    let mut bytes_needed: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut bytes_needed),
        )
    };
    if status != ERROR_SUCCESS || bytes_needed == 0 || bytes_needed > 64 {
        return None;
    }
    let mut buf = vec![0u8; bytes_needed as usize];
    let mut size = bytes_needed;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    Some(buf)
}

fn write_run_value(value: &str) -> Result<(), String> {
    let mut key = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("could not open startup registry key (error {})", status.0));
    }

    let wide: Vec<u16> = OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect();
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast(), wide.len() * 2) };
    let write_status = unsafe { RegSetValueExW(key, VALUE_NAME, None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(key);
    }

    if write_status != ERROR_SUCCESS {
        return Err(format!("could not write startup registry value (error {})", write_status.0));
    }
    Ok(())
}

fn delete_registry_value(subkey: PCWSTR, value_name: PCWSTR) -> Result<(), String> {
    let mut key = HKEY::default();
    let open_status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, None, KEY_SET_VALUE, &mut key) };
    if open_status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if open_status != ERROR_SUCCESS {
        return Err(format!("could not open startup registry key (error {})", open_status.0));
    }

    let del_status: WIN32_ERROR = unsafe { RegDeleteValueW(key, value_name) };
    unsafe {
        let _ = RegCloseKey(key);
    }

    if del_status == ERROR_SUCCESS || del_status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("could not remove startup registry value (error {})", del_status.0))
    }
}

fn remove_legacy_shortcut() {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let link = PathBuf::from(appdata)
        .join(r"Microsoft\Windows\Start Menu\Programs\Startup")
        .join(LEGACY_SHORTCUT_NAME);
    let _ = std::fs::remove_file(link);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_verbatim_and_unc_prefixes() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Tools\caelestia-win\caelestia-shell.exe")),
            r"C:\Tools\caelestia-win\caelestia-shell.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\caelestia-shell.exe")),
            r"\\server\share\caelestia-shell.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"D:\Apps\caelestia-shell.exe")),
            r"D:\Apps\caelestia-shell.exe"
        );
    }

    #[test]
    fn quotes_and_unquotes_run_commands() {
        let quoted = quote_command(r"C:\Program Files\Caelestia Win\caelestia-shell.exe");
        assert_eq!(quoted, "\"C:\\Program Files\\Caelestia Win\\caelestia-shell.exe\"");
        assert_eq!(quote_command(&quoted), quoted);
        assert_eq!(
            unquote_command(&quoted),
            r"C:\Program Files\Caelestia Win\caelestia-shell.exe"
        );
        assert_eq!(
            unquote_command("\"C:\\Tools\\caelestia-shell.exe\" --no-appbar"),
            r"C:\Tools\caelestia-shell.exe"
        );
    }

    #[test]
    fn decodes_windows_startup_approved_flags() {
        assert!(!is_startup_disabled_by_windows(&[]));
        assert!(!is_startup_disabled_by_windows(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!is_startup_disabled_by_windows(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(is_startup_disabled_by_windows(&[0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(is_startup_disabled_by_windows(&[0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_cli_startup_actions() {
        assert_eq!(parse_cli_action(&args(&[])), None);
        assert_eq!(parse_cli_action(&args(&["--no-appbar", "--toggle"])), None);
        assert_eq!(parse_cli_action(&args(&["--fast"])), None);
        assert_eq!(parse_cli_action(&args(&["--task-scheduler"])), None);

        assert_eq!(
            parse_cli_action(&args(&["--install-startup"])),
            Some(Ok(CliAction::Install(StartupMethod::RunKey)))
        );
        assert_eq!(
            parse_cli_action(&args(&["--install-startup", "--fast"])),
            Some(Ok(CliAction::Install(StartupMethod::TaskScheduler)))
        );
        assert_eq!(
            parse_cli_action(&args(&["--install-startup", "--task-scheduler"])),
            Some(Ok(CliAction::Install(StartupMethod::TaskScheduler)))
        );
        assert_eq!(
            parse_cli_action(&args(&["--fast", "--install-startup"])),
            Some(Ok(CliAction::Install(StartupMethod::TaskScheduler)))
        );
        assert_eq!(
            parse_cli_action(&args(&["--uninstall-startup"])),
            Some(Ok(CliAction::Uninstall))
        );
        assert_eq!(
            parse_cli_action(&args(&["--startup-status"])),
            Some(Ok(CliAction::Status))
        );

        assert!(matches!(
            parse_cli_action(&args(&["--install-startup", "--uninstall-startup"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--install-startup", "--startup-status"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--uninstall-startup", "--startup-status"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--uninstall-startup", "--fast"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--uninstall-startup", "--task-scheduler"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--startup-status", "--fast"])),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_cli_action(&args(&["--startup-status", "--task-scheduler"])),
            Some(Err(_))
        ));
    }

    #[test]
    fn resolves_status_precedence_and_helpers() {
        let task_exe = r"C:\Apps\Task\caelestia-shell.exe".to_string();
        let run_exe = r"C:\Apps\Run\caelestia-shell.exe".to_string();

        let status = resolve_status(Some((task_exe.clone(), true)), None);
        assert_eq!(
            status,
            StartupStatus::Enabled {
                target: task_exe.clone(),
                method: StartupMethod::TaskScheduler,
            }
        );
        assert!(status.is_enabled() && status.is_fast());

        let status = resolve_status(None, Some((run_exe.clone(), true)));
        assert_eq!(
            status,
            StartupStatus::Enabled {
                target: run_exe.clone(),
                method: StartupMethod::RunKey,
            }
        );
        assert!(status.is_enabled() && !status.is_fast());

        let status = resolve_status(Some((task_exe.clone(), false)), Some((run_exe.clone(), false)));
        assert_eq!(
            status,
            StartupStatus::DisabledByWindows {
                target: task_exe.clone(),
                method: StartupMethod::TaskScheduler,
            }
        );
        assert!(!status.is_enabled() && status.is_fast());

        let status = resolve_status(Some((task_exe.clone(), true)), Some((run_exe.clone(), true)));
        assert_eq!(
            status,
            StartupStatus::Enabled {
                target: task_exe.clone(),
                method: StartupMethod::TaskScheduler,
            }
        );
        assert!(status.is_enabled());
        assert_eq!(status.method(), Some(StartupMethod::TaskScheduler));
        assert!(status.is_fast());

        let status = resolve_status(Some((task_exe.clone(), true)), Some((run_exe.clone(), false)));
        assert_eq!(
            status,
            StartupStatus::Enabled {
                target: task_exe.clone(),
                method: StartupMethod::TaskScheduler,
            }
        );
        assert!(status.is_enabled());
        assert!(status.is_fast());

        let status = resolve_status(Some((task_exe.clone(), false)), Some((run_exe.clone(), true)));
        assert_eq!(
            status,
            StartupStatus::Enabled {
                target: run_exe.clone(),
                method: StartupMethod::RunKey,
            }
        );
        assert!(status.is_enabled());
        assert_eq!(status.method(), Some(StartupMethod::RunKey));
        assert!(!status.is_fast());

        let status = resolve_status(Some((task_exe.clone(), false)), None);
        assert_eq!(
            status,
            StartupStatus::DisabledByWindows {
                target: task_exe,
                method: StartupMethod::TaskScheduler,
            }
        );
        assert!(!status.is_enabled());
        assert_eq!(status.method(), Some(StartupMethod::TaskScheduler));
        assert!(status.is_fast());

        let status = resolve_status(None, Some((run_exe.clone(), false)));
        assert_eq!(
            status,
            StartupStatus::DisabledByWindows {
                target: run_exe,
                method: StartupMethod::RunKey,
            }
        );
        assert!(!status.is_enabled());
        assert_eq!(status.method(), Some(StartupMethod::RunKey));
        assert!(!status.is_fast());

        let status = resolve_status(None, None);
        assert_eq!(status, StartupStatus::Disabled);
        assert!(!status.is_enabled());
        assert_eq!(status.method(), None);
        assert!(!status.is_fast());
    }

    #[test]
    fn builds_task_helpers_and_matches_not_found_hresults() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, S_OK};

        assert_eq!(
            task_name_for_sid("S-1-5-21-123-456-789-1001"),
            "Caelestia Win - S-1-5-21-123-456-789-1001"
        );
        assert_eq!(
            working_dir_for_exe(r"C:\Program Files\Caelestia Win\caelestia-shell.exe"),
            Some(r"C:\Program Files\Caelestia Win".to_string())
        );
        assert_eq!(
            working_dir_for_exe(r"C:\Tools\caelestia-shell.exe"),
            Some(r"C:\Tools".to_string())
        );
        assert_eq!(
            working_dir_for_exe(r"C:\caelestia-shell.exe"),
            Some(r"C:\".to_string())
        );
        assert_eq!(
            working_dir_for_exe(r"\\server\share\caelestia-shell.exe"),
            Some(r"\\server\share\".to_string())
        );
        assert_eq!(
            working_dir_for_exe(r"\\server\share\Apps\caelestia-shell.exe"),
            Some(r"\\server\share\Apps".to_string())
        );
        assert_eq!(working_dir_for_exe("caelestia-shell.exe"), None);
        assert_eq!(working_dir_for_exe(""), None);

        assert!(is_task_not_found_hr(ERROR_FILE_NOT_FOUND.to_hresult()));
        assert!(is_task_not_found_hr(ERROR_PATH_NOT_FOUND.to_hresult()));
        assert!(!is_task_not_found_hr(E_ACCESSDENIED));
        assert!(!is_task_not_found_hr(S_OK));

        let sid = "S-1-5-21-123-456-789-1001";
        assert!(logon_trigger_matches_user("", sid));
        assert!(logon_trigger_matches_user(sid, sid));
        assert!(logon_trigger_matches_user("s-1-5-21-123-456-789-1001", sid));
        assert!(logon_trigger_matches_user(r"DESKTOP\User", sid));
        assert!(!logon_trigger_matches_user("S-1-5-21-123-456-789-1002", sid));
    }

    #[test]
    #[ignore = "registers and deletes a temporary Windows Task Scheduler task"]
    fn task_scheduler_round_trip_with_spaces() {
        struct TaskCleanup(String);
        impl Drop for TaskCleanup {
            fn drop(&mut self) {
                let _ = delete_scheduled_task_named(&self.0);
            }
        }

        let sid = current_user_sid().expect("current user SID");
        let task_name = format!("Caelestia Win Test - {sid} - {}", std::process::id());
        let _cleanup = TaskCleanup(task_name.clone());
        let exe_path = r"C:\Program Files\Caelestia Win Test\caelestia-shell.exe";

        register_scheduled_task_named(&task_name, &sid, exe_path)
            .expect("register temporary Task Scheduler task");
        assert_eq!(
            read_scheduled_task_named(&task_name, &sid).expect("read registered task"),
            Some((exe_path.to_string(), true))
        );

        // Snapshot & verify disabling only the logon trigger reports enabled=false.
        let (orig_xml, orig_enabled) = snapshot_scheduled_task_named(&task_name)
            .expect("snapshot registered task")
            .expect("snapshot present");
        assert!(orig_enabled);

        with_task_service(|service| unsafe {
            let folder = service
                .GetFolder(&BSTR::from(TASK_FOLDER_ROOT))
                .map_err(|e| e.to_string())?;
            let task = folder
                .GetTask(&BSTR::from(&task_name))
                .map_err(|e| e.to_string())?;
            let def = task.Definition().map_err(|e| e.to_string())?;
            let triggers = def.Triggers().map_err(|e| e.to_string())?;
            let trigger = triggers.get_Item(1).map_err(|e| e.to_string())?;
            trigger.SetEnabled(VARIANT_FALSE).map_err(|e| e.to_string())?;
            let empty = VARIANT::default();
            folder
                .RegisterTaskDefinition(
                    &BSTR::from(&task_name),
                    &def,
                    TASK_CREATE_OR_UPDATE.0,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .expect("disable temporary logon trigger");
        assert_eq!(
            read_scheduled_task_named(&task_name, &sid).expect("read trigger-disabled task"),
            Some((exe_path.to_string(), false))
        );

        // Restore snapshot and verify task-level disable also reports enabled=false.
        restore_scheduled_task_named(&task_name, &orig_xml, false)
            .expect("restore snapshot as disabled");
        assert_eq!(
            read_scheduled_task_named(&task_name, &sid).expect("read disabled restored task"),
            Some((exe_path.to_string(), false))
        );

        restore_scheduled_task_named(&task_name, &orig_xml, true)
            .expect("restore snapshot as enabled");
        assert_eq!(
            read_scheduled_task_named(&task_name, &sid).expect("read enabled restored task"),
            Some((exe_path.to_string(), true))
        );

        delete_scheduled_task_named(&task_name).expect("delete temporary Task Scheduler task");
        assert_eq!(
            read_scheduled_task_named(&task_name, &sid).expect("read deleted task"),
            None
        );
        delete_scheduled_task_named(&task_name)
            .expect("deleting missing task should be idempotent");
    }
}
