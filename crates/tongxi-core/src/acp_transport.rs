use std::path::{Path, PathBuf};
use std::process::Command;

type Result<T> = std::result::Result<T, String>;

pub enum Target {
    Windows(Option<PathBuf>),
    /// OpenCode 自带标准 ACP（`opencode acp`），不用桥。
    OpenCode,
    /// Antigravity 的 `agy` 没有 ACP：经 `antigravity_bridge.mjs` 把 `agy -p` 的 stream-json 转成 ACP。
    Antigravity,
    /// DSH：受管安装目录里的 `@deepseek-ai/dsh-acp`，经 `dsh_bridge.mjs` 起。
    Dsh,
    /// Claude Code：本机的 `claude` CLI，经 `claude_bridge.mjs` 转成 ACP。
    Claude,
    /// 旧 ACP 通路（WSL Hermes）。Hermes 已从 WSL 删除，同席现在走 `albion_openai`（见 albion.rs）；
    /// 这个变体暂时没人构造，留着只为回退时按 README 装回 WSL Hermes 再用。
    #[allow(dead_code, reason = "ACP 回退分支，MVP 已换 OpenAI 通路")]
    Albion {
        launcher: PathBuf,
        distro: String,
        repo: String,
        python: String,
        profile: String,
    },
}

pub(crate) fn native_root(directory: &Path, distro: &str, profile: &str) -> Result<String> {
    let location = directory.join("albion-wsl.json");
    let namespace = if location.is_file() {
        let value: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&location).map_err(|_| "阿尔比恩数据位置读取失败")?,
        )
        .map_err(|_| "阿尔比恩数据位置无效")?;
        if value["distro"] != distro || value["profile"] != profile {
            return Err("阿尔比恩数据属于其他 WSL 发行版或 profile，请使用独立数据目录".into());
        }
        uuid::Uuid::parse_str(value["namespace"].as_str().ok_or("阿尔比恩数据标识无效")?)
            .map_err(|_| "阿尔比恩数据标识无效")?
    } else {
        let namespace = uuid::Uuid::new_v4();
        let temporary = location.with_extension("json.tmp");
        std::fs::write(
            &temporary,
            serde_json::to_vec(&serde_json::json!({"namespace":namespace.to_string(),"distro":distro,"profile":profile})).unwrap(),
        )
        .map_err(|_| "阿尔比恩数据位置保存失败")?;
        std::fs::rename(temporary, &location).map_err(|_| "阿尔比恩数据位置保存失败")?;
        namespace
    };
    // Does not depend on Windows-drive automount, which is disabled on this PC.
    Ok(format!(
        "/root/.local/share/local-agent-hub/instances/{namespace}"
    ))
}

impl Target {
    /// OpenCode 的程序：npm 装的 `opencode.cmd` 只是壳，真身在旁边的 `node_modules/opencode-ai/bin/opencode.exe`。
    /// 每次连接都重新找，刚装好的不用重启同席。
    pub fn opencode_exe() -> Option<PathBuf> {
        std::env::var_os("AGENT_HUB_OPENCODE").map(PathBuf::from).filter(|path| path.is_file()).or_else(|| {
            crate::service_install::on_path_find(&["opencode.cmd", "opencode.exe"], |shell| {
                let beside = shell.parent()?.join("node_modules/opencode-ai/bin/opencode.exe");
                if beside.is_file() {
                    Some(beside)
                } else {
                    shell.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")).then_some(shell)
                }
            })
        })
    }
    /// Antigravity 的 `agy.exe`：AGENT_HUB_ANTIGRAVITY 优先，再找 PATH，最后是官方安装位置 %LOCALAPPDATA%gyin。
    pub fn antigravity_exe() -> Option<PathBuf> {
        std::env::var_os("AGENT_HUB_ANTIGRAVITY")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| crate::service_install::on_path_find(&["agy.exe"], Some))
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("agy/bin/agy.exe")).filter(|path| path.is_file()))
    }
    pub fn windows() -> Self {
        Self::Windows(Self::windows_python())
    }
    /// Windows Hermes 的 Python：官方安装器装在 `%LOCALAPPDATA%\hermes\hermes-agent\.venv`。
    /// 每次连接都重新找一遍——同席运行中刚装好的 Hermes 不用重启就能接上。
    pub fn windows_python() -> Option<PathBuf> {
        let valid = |path: &PathBuf| {
            path.is_absolute()
                && path.is_file()
                && path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("python.exe"))
        };
        if let Some(path) = std::env::var_os("AGENT_HUB_HERMES_PYTHON") {
            return Some(PathBuf::from(path)).filter(valid);
        }
        std::env::var_os("LOCALAPPDATA")
            .map(|root| PathBuf::from(root).join("hermes/hermes-agent/.venv/Scripts/python.exe"))
            .filter(valid)
            // 装在别处（自定义目录、pip / uv 装进某个虚拟环境）：从 PATH 上的 hermes.exe 找它旁边的 python.exe。
            .or_else(|| crate::service_install::on_path_find(&["hermes.exe"], |shell| Some(shell.parent()?.join("python.exe")).filter(valid)))
    }
    #[allow(dead_code, reason = "ACP 回退分支，MVP 已换 OpenAI 通路")]
    pub fn albion() -> Self {
        let setting =
            |name: &str, fallback: &str| std::env::var(name).unwrap_or_else(|_| fallback.into());
        let repo = setting("AGENT_HUB_ALBION_REPO", "/usr/local/lib/hermes-agent");
        Self::Albion {
            launcher: PathBuf::from(
                std::env::var_os("SystemRoot").unwrap_or_else(|| "C:/Windows".into()),
            )
            .join("System32/wsl.exe"),
            distro: setting("AGENT_HUB_ALBION_DISTRO", "Ubuntu"),
            python: setting(
                "AGENT_HUB_ALBION_PYTHON",
                &format!("{repo}/venv/bin/python"),
            ),
            profile: setting("AGENT_HUB_ALBION_PROFILE", "/root/.hermes/profiles/albion"),
            repo,
        }
    }
    pub fn id(&self) -> &'static str {
        match self {
            Self::Windows(_) => "hermes-win",
            Self::OpenCode => "opencode-win",
            Self::Antigravity => "antigravity-win",
            Self::Dsh => "dsh-win",
            Self::Claude => crate::claude::AGENT_ID,
            Self::Albion { .. } => "albion-wsl",
        }
    }
    pub fn key(&self) -> &'static str {
        match self {
            Self::Windows(_) => "hermes",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Dsh => "dsh",
            Self::Claude => "claude",
            Self::Albion { .. } => "albion",
        }
    }
    pub fn state_event(&self) -> &'static str {
        match self {
            Self::Windows(_) => "hermes-state",
            Self::OpenCode => "opencode-state",
            Self::Antigravity => "antigravity-state",
            Self::Dsh => "dsh-state",
            Self::Claude => "claude-state",
            Self::Albion { .. } => "albion-state",
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            Self::Windows(_) => "Hermes",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Dsh => "DSH",
            Self::Claude => "Claude",
            Self::Albion { .. } => "阿尔比恩",
        }
    }
    /// 桥只在 initialize 时读模型目录（Claude 跑 CLI、Antigravity 跑 `agy models`）：刷新模型要再握一次手。
    pub fn catalog_on_initialize(&self) -> bool {
        matches!(self, Self::Claude | Self::Antigravity)
    }
    /// 版本不信 initialize 报的：DSH 的 agentInfo 是 ACP 适配层自己的号，以安装目录的 package.json 为准。
    pub fn version(&self, directory: &Path) -> Option<String> {
        let Self::Dsh = self else { return None };
        let manifest = std::fs::read(crate::service_install::dsh_path(directory).ok()?.join("package.json")).ok()?;
        serde_json::from_slice::<serde_json::Value>(&manifest).ok()?["version"].as_str().map(String::from)
    }
    /// 一轮出错时补在错误后面的提示。
    pub fn error_hint(&self) -> Option<&'static str> {
        // DSH 只用它自己的配置，最常见的原因是还没在 DSH 里配好模型和 Key。
        matches!(self, Self::Dsh).then_some("DSH 用的是它自己的模型和 Key：还没配的话，到「成员与服务 → DSH → 登录 / 初次配置」打开 dsh web，在 Models 里填好后重新连接")
    }
    pub fn executable(&self) -> Option<String> {
        match self {
            Self::Windows(python) => python
                .clone()
                .or_else(Self::windows_python)
                .map(|path| path.to_string_lossy().into()),
            Self::OpenCode => Self::opencode_exe().map(|path| path.to_string_lossy().into()),
            Self::Antigravity => Self::antigravity_exe().map(|path| path.to_string_lossy().into()),
            Self::Dsh => crate::dsh::discover().map(|path| path.to_string_lossy().into()),
            Self::Claude => crate::claude::discover_executable().map(|path| path.to_string_lossy().into()),
            Self::Albion {
                launcher, python, ..
            } => Some(format!("{} → {python}", launcher.display())),
        }
    }
    pub fn cwd(&self, path: &Path) -> Result<String> {
        match self {
            Self::Windows(_) | Self::OpenCode | Self::Antigravity | Self::Dsh | Self::Claude => Ok(path.to_string_lossy().into()),
            Self::Albion {
                distro, profile, ..
            } => {
                let directory = path
                    .parent()
                    .and_then(Path::parent)
                    .ok_or("阿尔比恩会话目录无效")?;
                let leaf = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("阿尔比恩会话目录无效")?;
                Ok(format!(
                    "{}/workspaces/{leaf}",
                    native_root(directory, distro, profile)?
                ))
            }
        }
    }
    pub fn command(&self, directory: &Path) -> Result<Command> {
        self.command_profile(directory, None)
    }
    /// `profile` 只对 Windows Hermes 有效：用那个 profile 另起一个进程（数据目录也分开）。
    pub fn command_profile(&self, directory: &Path, profile: Option<&str>) -> Result<Command> {
        let data = match profile {
            Some(name) => directory.join(format!("{}-native-{name}", self.key())),
            None => directory.join(format!("{}-native", self.key())),
        };
        match self {
            Self::OpenCode => {
                let exe = Self::opencode_exe().ok_or("未找到 OpenCode，请先安装（npm i -g opencode-ai），或设置 AGENT_HUB_OPENCODE")?;
                let mut command = Command::new(exe);
                command.arg("acp");
                Ok(command)
            }
            Self::Antigravity => {
                let exe = Self::antigravity_exe().ok_or("未找到 Antigravity CLI（agy），请先安装并登录，或设置 AGENT_HUB_ANTIGRAVITY")?;
                let node = crate::claude::discover_node().ok_or("未找到 Node 运行时，Antigravity 的桥要用 Node")?;
                let mut command = Command::new(node);
                command.args(["--input-type=module", "-e", include_str!("antigravity_bridge.mjs")]).arg(exe).arg(data);
                Ok(command)
            }
            Self::Dsh => {
                let node = crate::dsh::discover().ok_or("未找到 Windows DSH Node 环境，请检查安装或 AGENT_HUB_DSH_NODE")?;
                let installation = crate::service_install::dsh_path(directory)?;
                if !installation.is_absolute() || !installation.join("package.json").is_file() {
                    return Err("DSH 安装目录不可用，请检查 AGENT_HUB_DSH_INSTALLATION".into());
                }
                let mut command = Command::new(node);
                command.args(["--input-type=module", "-e", include_str!("dsh_bridge.mjs")]).arg(installation).arg(data);
                command.current_dir(directory);
                command.env_remove("AGENT_HUB_DSH_PROJECT_MODE");
                // 共用她自己的 DSH 家目录（同一个会话库）：外层设了就照用（测试隔离），
                // 否则指向真实的 ~/.dsh；库不存在时不给变量，桥回退到同席隔离目录。
                if let Some(home) = crate::dsh::resolved_dsh_home() {
                    command.env("AGENT_HUB_DSH_HOME", home);
                }
                Ok(command)
            }
            Self::Claude => {
                // 每次连接现查：用户装完 Node 不用重启同席。
                let node = crate::claude::discover_node()
                    .ok_or("同席连 Claude 需要 Node.js：请在「成员」页点安装，或装好 Node.js 后重新连接")?;
                let executable = crate::claude::discover_executable()
                    .ok_or("未找到 Claude Code，请检查 PATH 或 AGENT_HUB_CLAUDE_EXE")?;
                let mut command = Command::new(node);
                command.args(["--input-type=module", "-e", include_str!("claude_bridge.mjs")]).arg(executable).arg(data);
                command.current_dir(directory);
                for name in crate::claude::nested_session_markers() {
                    command.env_remove(name);
                }
                Ok(command)
            }
            Self::Windows(python) => {
                let python = python.clone().or_else(Self::windows_python).ok_or(
                    "未找到 Windows Hermes，请在「成员与服务 → 接入成员」里一键安装，或设置 AGENT_HUB_HERMES_PYTHON",
                )?;
                let python = &python;
                let repo = python
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::parent)
                    .ok_or("Hermes 安装路径不完整")?;
                // 自更新装法下，从旧 .venv 起的进程会被 Hermes 再拉起一个托管 Python 子进程，Windows 上父进程只能挂着等它，
                // 白占两个进程约 30MB。先问她自己的 resolve_store_python 直接起托管 Python（参数照她重启时的 -u -I），问不出照旧。
                let store = hermes_store_python(python, repo);
                let mut command = Command::new(store.as_deref().unwrap_or(python));
                command.arg("-u");
                if store.is_some() {
                    command.arg("-I");
                }
                command
                    .args(["-c", include_str!("hermes_bridge.py")])
                    .arg(repo)
                    .arg(data);
                let root = repo.parent().ok_or("Hermes 主目录不存在")?;
                let home = match profile {
                    Some(name) => crate::service_updates::hermes_home_named(root, Some(name)),
                    None => crate::service_updates::hermes_home_in(root),
                };
                if !home.join("config.yaml").is_file() {
                    return Err(format!("Hermes profile 不存在：{}，请在「成员与服务」里重新选择", home.display()));
                }
                let home = home.as_path();
                command.env("HERMES_HOME", home);
                // 指向真实会话库：面板能列出并续聊她自己的历史会话（同一个家目录下的 state.db）。
                // 不给这个变量时桥会退回同席自己的隔离库，删掉即可回退。
                if std::env::var_os("AGENT_HUB_HERMES_SESSION_DB").is_none() {
                    command.env("AGENT_HUB_HERMES_SESSION_DB", home.join("state.db"));
                }
                Ok(command)
            }
            Self::Albion {
                launcher,
                distro,
                repo,
                python,
                profile,
            } => {
                if !launcher.is_file() {
                    return Err("未找到 WSL，请检查 Ubuntu 安装".into());
                }
                if [repo, python, profile]
                    .iter()
                    .any(|value| !value.starts_with('/') || value.contains('\0'))
                    || distro.is_empty()
                    || distro.starts_with('-')
                {
                    return Err("阿尔比恩 WSL 配置需要有效发行版与 Linux 绝对路径".into());
                }
                let source = format!(
                    "{}\n{}",
                    include_str!("albion_prefix.py"),
                    include_str!("hermes_bridge.py")
                );
                let data = format!("{}/albion-native", native_root(directory, distro, profile)?);
                // Windows 的环境变量过不去 wsl.exe（实测），所以库路径走命令行参数。
                // 测试隔离模式（外层已设变量）就用同席自己的库，否则共用她 profile 的真实库。
                let session_db = if std::env::var_os("AGENT_HUB_HERMES_SESSION_DB").is_some() {
                    format!("{data}/sessions.db")
                } else {
                    format!("{profile}/state.db")
                };
                let mut command = Command::new(launcher);
                command.args([
                    "--distribution",
                    distro,
                    "--exec",
                    python,
                    "-u",
                    "-c",
                    &source,
                    repo,
                    &data,
                    profile,
                    &session_db,
                ]);
                Ok(command)
            }
        }
    }
}

/// Hermes 自己选定的托管 Python（`hermes_cli._launchers.resolve_store_python`）；不是自更新装法或问不出就 None。
fn hermes_store_python(venv_python: &Path, repo: &Path) -> Option<PathBuf> {
    const PROBE: &str = "import sys; from pathlib import Path; r = Path(sys.argv[1]); sys.path.insert(0, str(r)); \
from hermes_cli._launchers import resolve_store_python; print(resolve_store_python(r) or '')";
    let mut probe = Command::new(venv_python);
    probe.args(["-I", "-c", PROBE]).arg(repo).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut probe, 0x0800_0000); // CREATE_NO_WINDOW
    let out = probe.output().ok().filter(|out| out.status.success())?;
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    (path.is_absolute() && path.is_file()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_namespaces_survive_restart_and_do_not_depend_on_windows_mounts() {
        let directory = std::env::temp_dir().join(format!("hub-native-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let root = native_root(&directory, "Ubuntu", "/root/.hermes/profiles/albion").unwrap();
        assert_eq!(
            root,
            native_root(&directory, "Ubuntu", "/root/.hermes/profiles/albion").unwrap()
        );
        assert!(native_root(&directory, "Other", "/root/.hermes/profiles/albion").is_err());
        assert!(root.starts_with("/root/.local/share/local-agent-hub/instances/"));
        std::fs::write(
            directory.join("albion-wsl.json"),
            br#"{"namespace":"../../private"}"#,
        )
        .unwrap();
        assert!(native_root(&directory, "Ubuntu", "/root/.hermes/profiles/albion").is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
