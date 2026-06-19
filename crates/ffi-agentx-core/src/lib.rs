use product_agentx::{
    delivery::{
        DeliveryManager, ECOMMDeliveryConfig, EnterpriseOSDeliveryConfig, IMDeliveryConfig,
    },
    identity::IdentityBootstrap,
    lifecycle::{LifecyclePhase, LifecycleSupervisor},
    platform::PlatformClient,
    runtime::{RestartPolicy, RuntimeShell},
    setup::SetupWizard,
    system::{ServiceConfig, SystemIntegration},
};

fn cstr_to_string(ptr: *const i8) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let cstr = std::ffi::CStr::from_ptr(ptr);
        Some(cstr.to_string_lossy().to_string())
    }
}

fn string_to_cstr_or_null(s: String) -> *mut i8 {
    match std::ffi::CString::new(s) {
        Ok(cstr) => cstr.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn string_to_cstr_or_empty(s: String) -> *mut i8 {
    match std::ffi::CString::new(s) {
        Ok(cstr) => cstr.into_raw(),
        Err(_) => {
            let empty = std::ffi::CString::new("").unwrap();
            empty.into_raw()
        }
    }
}

#[no_mangle]
pub extern "C" fn agentx_identity_bootstrap(
    home_path: *const i8,
    agent_name: *const i8,
    version: *const i8,
) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let name = match cstr_to_string(agent_name) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let ver = match cstr_to_string(version) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
    match bootstrap.bootstrap(&name, &ver) {
        Ok(result) => {
            let json = serde_json::to_string(&result.identity).unwrap_or_default();
            string_to_cstr_or_null(json)
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn agentx_lifecycle_install(
    home_path: *const i8,
    agent_name: *const i8,
    version: *const i8,
) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };
    let name = match cstr_to_string(agent_name) {
        Some(s) => s,
        None => return -1,
    };
    let ver = match cstr_to_string(version) {
        Some(s) => s,
        None => return -1,
    };

    let mut supervisor = LifecycleSupervisor::new(std::path::PathBuf::from(&home));
    match supervisor.install(&name, &ver) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_lifecycle_start(home_path: *const i8) -> i32 {
    agentx_lifecycle_start_with_policy(home_path, std::ptr::null())
}

#[no_mangle]
pub extern "C" fn agentx_lifecycle_start_with_policy(
    home_path: *const i8,
    restart_policy: *const i8,
) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let policy = match cstr_to_string(restart_policy).as_deref() {
        Some("never") => RestartPolicy::Never,
        Some("always") => RestartPolicy::Always,
        _ => RestartPolicy::OnFailure,
    };
    let mut shell = RuntimeShell::new(std::path::PathBuf::from(&home));
    if let Some(existing_pid) = shell.read_pidfile() {
        if RuntimeShell::is_process_alive(existing_pid) {
            return 1;
        }
    }

    match shell.start(policy) {
        Ok(pid) => {
            let _ = shell.save_state();
            let mut retries = 0;
            while retries < 20 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if RuntimeShell::is_process_alive(pid) {
                    return 0;
                }
                retries += 1;
            }
            -3
        }
        Err(_e) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_lifecycle_stop(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut shell = RuntimeShell::new(std::path::PathBuf::from(&home));
    let stopped_pid = shell.read_pidfile();
    match shell.stop() {
        Ok(_) => {
            let _ = shell.save_state();
            if let Some(pid) = stopped_pid {
                let mut retries = 0;
                while retries < 30 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if !RuntimeShell::is_process_alive(pid) {
                        return 0;
                    }
                    retries += 1;
                }
                return -3;
            }
            0
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_lifecycle_phase(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut supervisor = LifecycleSupervisor::new(std::path::PathBuf::from(&home));
    let _ = supervisor.load_state();
    match supervisor.phase() {
        LifecyclePhase::Uninitialized => 0,
        LifecyclePhase::Installed => 1,
        LifecyclePhase::Configured => 2,
        LifecyclePhase::Activated => 3,
        LifecyclePhase::Running => 4,
        LifecyclePhase::Stopped => 5,
        LifecyclePhase::Crashed => 6,
        LifecyclePhase::Upgrading => 7,
        LifecyclePhase::Decommissioned => 8,
    }
}

#[no_mangle]
pub extern "C" fn agentx_doctor(home_path: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let identity_bootstrap =
        IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
    let agin = identity_bootstrap
        .load()
        .map(|i| i.agin)
        .unwrap_or_default();
    let version = identity_bootstrap
        .load()
        .map(|i| i.version)
        .unwrap_or_else(|_| "unknown".to_string());

    let shell = RuntimeShell::new(std::path::PathBuf::from(&home));
    let report = shell.run_doctor(&agin, &version);

    let json = serde_json::to_string(&report).unwrap_or_default();
    string_to_cstr_or_null(json)
}

#[no_mangle]
pub extern "C" fn agentx_free_string(s: *mut i8) {
    if !s.is_null() {
        unsafe {
            let _ = std::ffi::CString::from_raw(s);
        }
    }
}

#[no_mangle]
pub extern "C" fn agentx_runtime_status(home_path: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let home_path = std::path::PathBuf::from(&home);
    let identity_bootstrap = IdentityBootstrap::new(home_path.join("identity"));
    let identity = match identity_bootstrap.load() {
        Ok(identity) => identity,
        Err(_) => return std::ptr::null_mut(),
    };
    let shell = RuntimeShell::new(home_path);
    let status = shell.observe_status(&identity.agin, &identity.instance_id, &identity.version);
    string_to_cstr_or_null(serde_json::to_string(&status).unwrap_or_default())
}

#[no_mangle]
pub extern "C" fn agentx_runtime_persist_evidence(home_path: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let home_path = std::path::PathBuf::from(&home);
    let identity_bootstrap = IdentityBootstrap::new(home_path.join("identity"));
    let identity = match identity_bootstrap.load() {
        Ok(identity) => identity,
        Err(_) => return std::ptr::null_mut(),
    };
    let shell = RuntimeShell::new(home_path);
    match shell.persist_runtime_status_evidence(
        &identity.agin,
        &identity.instance_id,
        &identity.version,
    ) {
        Ok(status) => string_to_cstr_or_null(serde_json::to_string(&status).unwrap_or_default()),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn agentx_platform_connect(
    home_path: *const i8,
    endpoint: *const i8,
    api_key: *const i8,
) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };
    let ep_str = match cstr_to_string(endpoint) {
        Some(s) => s,
        None => return -1,
    };
    let key = match cstr_to_string(api_key) {
        Some(s) => s,
        None => return -1,
    };

    let mut client = PlatformClient::new(std::path::PathBuf::from(&home).join("platform"));
    let ep = product_agentx::platform::PlatformEndpoint::from_base_url(&ep_str);
    if client.connect(&ep).is_err() {
        return -1;
    }
    if !key.is_empty() {
        let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
        if let Ok(identity) = bootstrap.load() {
            if client
                .authenticate(
                    &identity.agin,
                    &identity.fingerprint,
                    &identity.issuer,
                    &identity.version,
                    &identity.instance_id,
                    &key,
                )
                .is_err()
            {
                return -2;
            }
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn agentx_platform_disconnect(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut client = PlatformClient::new(std::path::PathBuf::from(&home).join("platform"));
    let _ = client.load_session();
    match client.disconnect() {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_platform_heartbeat(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut client = PlatformClient::new(std::path::PathBuf::from(&home).join("platform"));
    if client.load_session().is_err() {
        return -1;
    }
    let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
    if let Ok(identity) = bootstrap.load() {
        match client.send_heartbeat(&identity.agin, &identity.instance_id, "healthy", 0, 0) {
            Ok(resp) if resp.acknowledged => 0,
            Ok(_) => 1,
            Err(_) => -1,
        }
    } else {
        -2
    }
}

#[no_mangle]
pub extern "C" fn agentx_system_install_service(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut sys = SystemIntegration::new(std::path::PathBuf::from(&home).join("system"));
    let _ = sys.load_state();
    let config = ServiceConfig::for_agentx(&home, "/usr/local/bin/agentx");
    match sys.install_service(&config) {
        Ok(_) => {
            let _ = sys.save_state();
            0
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_system_uninstall_service(home_path: *const i8) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut sys = SystemIntegration::new(std::path::PathBuf::from(&home).join("system"));
    let _ = sys.load_state();
    match sys.uninstall_service() {
        Ok(_) => {
            let _ = sys.save_state();
            0
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_system_status(home_path: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let mut sys = SystemIntegration::new(std::path::PathBuf::from(&home).join("system"));
    let _ = sys.load_state();
    let status = sys.refresh_service_status();
    let payload = serde_json::json!({
        "platform": sys.state().platform,
        "service_status": status,
        "service": sys.state().service,
        "auto_start": sys.state().auto_start,
        "tray": sys.state().tray,
    });
    string_to_cstr_or_null(payload.to_string())
}

#[no_mangle]
pub extern "C" fn agentx_system_auto_start(home_path: *const i8, enable: i32) -> i32 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return -1,
    };

    let mut sys = SystemIntegration::new(std::path::PathBuf::from(&home).join("system"));
    let _ = sys.load_state();
    let result = if enable != 0 {
        let config = ServiceConfig::for_agentx(&home, "/usr/local/bin/agentx");
        sys.enable_auto_start(&config)
    } else {
        sys.disable_auto_start()
    };
    match result {
        Ok(_) => {
            let _ = sys.save_state();
            0
        }
        Err(_) => -1,
    }
}

#[no_mangle]
pub extern "C" fn agentx_delivery_bind_eos(
    home_path: *const i8,
    organization_id: *const i8,
    fleet_id: *const i8,
    api_endpoint: *const i8,
    auth_token_ref: *const i8,
) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let org_id = match cstr_to_string(organization_id) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let fleet = match cstr_to_string(fleet_id) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let endpoint = match cstr_to_string(api_endpoint) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let token = match cstr_to_string(auth_token_ref) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let mut mgr = DeliveryManager::new(std::path::PathBuf::from(&home).join("delivery"));
    let _ = mgr.load_profile();

    if mgr.profile().is_none() {
        let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
        if let Ok(identity) = bootstrap.load() {
            let _ = mgr.create_profile(
                &identity.agin,
                &identity.version,
                product_agentx::delivery::DeliveryMode::MultiProduct,
            );
        }
    }

    let fleet_id_opt = if fleet.is_empty() { None } else { Some(fleet) };

    match mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
        organization_id: org_id,
        fleet_id: fleet_id_opt,
        api_endpoint: endpoint,
        auth_token_ref: token,
        task_poll_interval_ms: 5000,
        command_endpoint: String::new(),
        event_webhook: None,
        role: product_agentx::registration::AgentRole::Worker,
    }) {
        Ok(result) => {
            let json = serde_json::to_string(&result).unwrap_or_default();
            string_to_cstr_or_null(json)
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn agentx_delivery_bind_im(
    home_path: *const i8,
    organization_id: *const i8,
    api_endpoint: *const i8,
    auth_token_ref: *const i8,
) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let org_id = match cstr_to_string(organization_id) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let endpoint = match cstr_to_string(api_endpoint) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let token = match cstr_to_string(auth_token_ref) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let mut mgr = DeliveryManager::new(std::path::PathBuf::from(&home).join("delivery"));
    let _ = mgr.load_profile();

    if mgr.profile().is_none() {
        let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
        if let Ok(identity) = bootstrap.load() {
            let _ = mgr.create_profile(
                &identity.agin,
                &identity.version,
                product_agentx::delivery::DeliveryMode::MultiProduct,
            );
        }
    }

    match mgr.bind_im(&IMDeliveryConfig {
        organization_id: org_id,
        user_id: None,
        api_endpoint: endpoint,
        auth_token_ref: token,
        presence_mode: product_agentx::delivery::IMPresenceMode::OnDemand,
        message_endpoint: String::new(),
        notification_endpoint: None,
    }) {
        Ok(result) => {
            let json = serde_json::to_string(&result).unwrap_or_default();
            string_to_cstr_or_null(json)
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn agentx_delivery_bind_ecomm(
    home_path: *const i8,
    merchant_id: *const i8,
    api_endpoint: *const i8,
    auth_token_ref: *const i8,
) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let mid = match cstr_to_string(merchant_id) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let endpoint = match cstr_to_string(api_endpoint) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let token = match cstr_to_string(auth_token_ref) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let mut mgr = DeliveryManager::new(std::path::PathBuf::from(&home).join("delivery"));
    let _ = mgr.load_profile();

    if mgr.profile().is_none() {
        let bootstrap = IdentityBootstrap::new(std::path::PathBuf::from(&home).join("identity"));
        if let Ok(identity) = bootstrap.load() {
            let _ = mgr.create_profile(
                &identity.agin,
                &identity.version,
                product_agentx::delivery::DeliveryMode::MultiProduct,
            );
        }
    }

    match mgr.bind_ecomm(&ECOMMDeliveryConfig {
        merchant_id: mid,
        platform_id: None,
        api_endpoint: endpoint,
        auth_token_ref: token,
        store_scope: product_agentx::delivery::ECOMMStoreScope::SingleStore,
        order_endpoint: String::new(),
        product_endpoint: None,
    }) {
        Ok(result) => {
            let json = serde_json::to_string(&result).unwrap_or_default();
            string_to_cstr_or_null(json)
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn agentx_delivery_list(home_path: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    let mut mgr = DeliveryManager::new(std::path::PathBuf::from(&home).join("delivery"));
    let _ = mgr.load_profile();

    let bindings = mgr.list_bindings();
    let json = serde_json::to_string(&bindings).unwrap_or_default();
    string_to_cstr_or_empty(json)
}

#[no_mangle]
pub extern "C" fn agentx_setup_wizard(home_path: *const i8, agent_name: *const i8) -> *mut i8 {
    let home = match cstr_to_string(home_path) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let name = match cstr_to_string(agent_name) {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };

    match SetupWizard::quick_setup(
        std::path::PathBuf::from(&home),
        &name,
        "0.1.0",
        product_agentx::config::RuntimeMode::Standalone,
    ) {
        Ok(result) => {
            let json = serde_json::to_string(&result).unwrap_or_default();
            string_to_cstr_or_null(json)
        }
        Err(_) => std::ptr::null_mut(),
    }
}


