//! 后端核心状态容器：收编所有托管运行时、存储、事件总线、维护锁与生命周期控制。

use crate::events::EventBus;
use crate::shell::Shell;
use crate::store::Store;
use crate::{
    albion, claude, codex, discussion, dsh, hermes, pricing, project_brain, prompts,
    service_updates, services, updater,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub struct Core {
    pub directory: PathBuf,
    pub store: Arc<Mutex<Store>>,
    pub events: Arc<EventBus>,
    pub shell: Arc<dyn Shell>,
    pub maintenance: Arc<services::MaintenanceLock>,

    pub codex: Arc<codex::Runtime>,
    pub hermes: Arc<hermes::Runtime>,
    pub dsh: Arc<dsh::Runtime>,
    pub claude: Arc<claude::Runtime>,
    pub albion: Arc<albion::Brain>,
    pub opencode: Arc<hermes::Runtime>,
    pub antigravity: Arc<hermes::Runtime>,

    pub discussion: Arc<discussion::Runtime>,
    pub courier: Arc<project_brain::Courier>,
    pub gateway: OnceLock<crate::remote_gateway::Gateway>,
    pub shutdown: Arc<AtomicBool>,
    quitting: AtomicBool,
}

impl Core {
    /// 按原启动顺序初始化全部存储、运行时与后台投递线程。
    pub fn boot(
        directory: PathBuf,
        events: Arc<EventBus>,
        shell: Arc<dyn Shell>,
    ) -> Result<Arc<Self>, String> {
        prompts::set_prompt_dir(directory.join("prompts"));
        updater::clean_previous();
        pricing::init(&directory);
        let store = Arc::new(Mutex::new(Store::open(&directory.join("hub.db"))?));
        service_updates::set_hermes_profile(store.lock().unwrap().hermes_profile());
        project_brain::backgrounds_lost(&store.lock().unwrap());

        let shutdown = Arc::new(AtomicBool::new(false));
        let codex = codex::Runtime::new(events.clone(), store.clone(), directory.clone());
        codex.watch_quota_resume();
        let hermes = hermes::Runtime::new(events.clone(), store.clone(), directory.clone());
        let dsh = dsh::Runtime::new(events.clone(), store.clone(), directory.clone());
        let claude = claude::Runtime::new(events.clone(), store.clone(), directory.clone());
        let albion = Arc::new(albion::Brain::new(
            events.clone(),
            store.clone(),
            directory.clone(),
        ));
        let opencode = hermes::Runtime::with_target(
            events.clone(),
            store.clone(),
            directory.clone(),
            crate::acp_transport::Target::OpenCode,
        );
        let antigravity = hermes::Runtime::with_target(
            events.clone(),
            store.clone(),
            directory.clone(),
            crate::acp_transport::Target::Antigravity,
        );

        let discussion = discussion::Runtime::new(
            events.clone(),
            store.clone(),
            codex.clone(),
            hermes.clone(),
            dsh.clone(),
            claude.clone(),
            albion.clone(),
            opencode.clone(),
            antigravity.clone(),
        );
        let courier = project_brain::Courier::start(
            events.clone(),
            store.clone(),
            codex.clone(),
            hermes.clone(),
            dsh.clone(),
            claude.clone(),
            opencode.clone(),
            antigravity.clone(),
            shutdown.clone(),
        );

        let core = Arc::new(Self {
            directory,
            store,
            events,
            shell,
            maintenance: Arc::new(services::MaintenanceLock::default()),
            codex,
            hermes,
            dsh,
            claude,
            albion,
            opencode,
            antigravity,
            discussion,
            courier,
            gateway: OnceLock::new(),
            shutdown,
            quitting: AtomicBool::new(false),
        });
        // 启动时顺手清一遍受管成员的旧版本槽（以前升级一次留一份、从不删）；抢不到维护锁就是正在升级，跳过。
        if !cfg!(test) {
            let core = core.clone();
            std::thread::spawn(move || {
                for layout in [crate::service_install::Layout::DSH, crate::service_install::Layout::CODEX] {
                    if let Ok(_lease) = core.maintenance.register(layout.slot, "prune", false) {
                        let _ = crate::service_apply::prune_member(&core.directory, &layout);
                    }
                }
            });
        }
        Ok(core)
    }

    pub fn with_store<T>(
        &self,
        action: impl FnOnce(&mut Store) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| "本地数据暂不可用，请重启软件".to_string())?;
        action(&mut store)
    }

    pub fn runtime_snapshot(&self, agent_id: &str) -> Option<codex::RuntimeSnapshot> {
        Some(match agent_id {
            "codex-win" => self.codex.snapshot(),
            "hermes-win" => self.hermes.snapshot(),
            "dsh-win" => self.dsh.snapshot(),
            "claude-win" => self.claude.snapshot(),
            "albion-wsl" => self.albion.snapshot(),
            "opencode-win" => self.opencode.snapshot(),
            "antigravity-win" => self.antigravity.snapshot(),
            _ => return None,
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn native_snapshot(&self, agent_id: &str) -> Result<codex::RuntimeSnapshot, String> {
        match agent_id {
            "codex-win" => Ok(self.codex.snapshot()),
            "dsh-win" => Ok(self.dsh.snapshot()),
            "claude-win" => Ok(self.claude.snapshot()),
            "hermes-win" => Ok(self.hermes.snapshot()),
            "opencode-win" => Ok(self.opencode.snapshot()),
            "antigravity-win" => Ok(self.antigravity.snapshot()),
            _ => Err("陪伴通过它自己的服务对话，没有 CLI 可以打开".into()),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn guard_all<T>(
        &self,
        conversation_id: &str,
        action: impl FnOnce(&mut Store) -> Result<T, String>,
    ) -> Result<T, String> {
        self.albion.guard(conversation_id, || {
            self.dsh.guard(conversation_id, || {
                self.claude.guard(conversation_id, || {
                    self.hermes.guard(conversation_id, || {
                        self.opencode.guard(conversation_id, || {
                            self.antigravity.guard(conversation_id, || {
                                self.codex.mutate(conversation_id, action)
                            })
                        })
                    })
                })
            })
        })
    }

    /// 关同席：有主脑正在回复就先让它写交接，写完（最多两分钟）再退出；等的时候再关一次直接退出。
    pub fn request_quit(self: &Arc<Self>) {
        if self.quitting.swap(true, Ordering::SeqCst) {
            self.shell.exit(0);
            return;
        }
        let core = Arc::clone(self);
        std::thread::spawn(move || {
            let chats = core.courier.wrap_up_all();
            if !chats.is_empty() {
                core.events.emit("brain-wrap-up", &chats.len());
                for _ in 0..120 {
                    if core.shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                    if !core.courier.wrapping(&chats) {
                        break;
                    }
                }
            }
            core.shell.exit(0);
        });
    }

    /// 进程真正退出前停掉后台循环、讨论、远程网关与全部成员运行时。
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(gateway) = self.gateway.get() {
            gateway.stop();
        }
        self.discussion.stop();
        self.codex.stop();
        self.hermes.stop();
        self.dsh.stop();
        self.claude.stop();
        self.albion.stop();
        self.opencode.stop();
        self.antigravity.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::NoopShell;
    use std::sync::atomic::{AtomicI32, AtomicUsize};
    use std::time::Instant;

    struct RecordingShell {
        exits: AtomicUsize,
        last_code: AtomicI32,
    }

    impl RecordingShell {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                exits: AtomicUsize::new(0),
                last_code: AtomicI32::new(-1),
            })
        }
    }

    impl Shell for RecordingShell {
        fn exit(&self, code: i32) {
            self.exits.fetch_add(1, Ordering::SeqCst);
            self.last_code.store(code, Ordering::SeqCst);
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tongxi-core-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn noop_shell_defaults_and_exit_work() {
        let shell = NoopShell;
        assert!(!shell.hud_shortcut_registered());
        assert_eq!(shell.main_window_hwnd(), 0);
        assert!(shell.set_hud_enabled(true).is_err());
        assert!(shell.set_hud_bounds(0.0, 0.0, 500.0, 300.0).is_err());
        shell.exit(0);
    }

    #[test]
    fn core_boot_helpers_and_shutdown_stop_background_threads() {
        let dir = temp_dir("boot");
        let events = EventBus::new();
        let core = Core::boot(dir.clone(), events, Arc::new(NoopShell)).unwrap();

        let initial = core
            .with_store(|store| store.list("", false))
            .unwrap();
        assert!(!initial.is_empty());

        for agent in [
            "codex-win",
            "hermes-win",
            "dsh-win",
            "claude-win",
            "albion-wsl",
            "opencode-win",
            "antigravity-win",
        ] {
            assert!(core.runtime_snapshot(agent).is_some(), "missing {agent}");
        }
        assert!(core.runtime_snapshot("unknown").is_none());
        assert!(core.native_snapshot("codex-win").is_ok());
        assert!(core.native_snapshot("albion-wsl").is_err());

        let guarded = core
            .guard_all("nonexistent", |store| store.list("", false))
            .unwrap();
        assert_eq!(guarded.len(), initial.len());

        // 验证双轨克隆的 MaintenanceLock 与 core.maintenance 共享同一份底层锁表。
        let mirror_lock = (*core.maintenance).clone();
        let _held = core.maintenance.register("codex-win", "check", false).unwrap();
        assert!(mirror_lock.held("codex-win"));
        assert!(mirror_lock.register("codex-win", "prepare", false).is_err());
        drop(_held);
        assert!(!mirror_lock.held("codex-win"));

        core.shutdown();
        assert!(core.shutdown.load(Ordering::SeqCst));
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn request_quit_exits_when_idle_and_second_call_exits_immediately() {
        let dir = temp_dir("quit");
        let shell = RecordingShell::new();
        let core = Core::boot(dir.clone(), EventBus::new(), shell.clone()).unwrap();

        // 模拟已经在等待收尾时再次触发关闭：第二次应同步直退。
        core.quitting.store(true, Ordering::SeqCst);
        core.request_quit();
        assert_eq!(shell.exits.load(Ordering::SeqCst), 1);
        assert_eq!(shell.last_code.load(Ordering::SeqCst), 0);

        // 重置标志测首次触发（当前无主脑回复，应立刻在后台收尾并调 exit(0)）。
        core.quitting.store(false, Ordering::SeqCst);
        core.request_quit();
        let deadline = Instant::now() + Duration::from_secs(2);
        while shell.exits.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(shell.exits.load(Ordering::SeqCst), 2);
        assert_eq!(shell.last_code.load(Ordering::SeqCst), 0);

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn brain_watch_thread_exits_promptly_on_shutdown() {
        let dir = temp_dir("watch");
        let store = Arc::new(Mutex::new(Store::open(&dir.join("hub.db")).unwrap()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let handle = crate::brain_watch::start(EventBus::new(), store, shutdown.clone());
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        shutdown.store(true, Ordering::SeqCst);
        handle.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "brain_watch took too long to exit after shutdown"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
