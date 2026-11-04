use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct Config {
    pub state_dir: PathBuf,
    pub bridge_path: PathBuf,
    pub node: String,
}
impl Config {
    pub fn new(settings: &HashMap<String, String>) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        Self {
            state_dir: settings
                .get("KOBO_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("state")),
            bridge_path: settings
                .get("KOBO_BRIDGE_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("bridge/kobo.mjs")),
            node: settings
                .get("KOBO_NODE")
                .cloned()
                .unwrap_or_else(|| "node".into()),
        }
    }
}

pub struct Job {
    child: Child,
    output: PathBuf,
    errors: PathBuf,
    started: Instant,
    timeout: u64,
}
impl Job {
    pub fn start(config: &Config, action: &str, id: Option<&str>) -> Result<Self, String> {
        fs::create_dir_all(&config.state_dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&config.state_dir, fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let output = config
            .state_dir
            .join(format!("job-{}-{stamp}.json", std::process::id()));
        let errors = output.with_extension("log");
        let private_file = |path: &PathBuf| {
            let mut o = fs::OpenOptions::new();
            o.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            o.open(path).map_err(|e| e.to_string())
        };
        let out = private_file(&output)?;
        let err = private_file(&errors)?;
        let mut cmd = Command::new(&config.node);
        cmd.arg(&config.bridge_path)
            .arg(action)
            .arg(&config.state_dir);
        if let Some(id) = id {
            cmd.arg(id);
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .map_err(|_| "無法啟動 Kobo bridge；請確認 Node.js 已安裝".to_string())?;
        Ok(Self {
            child,
            output,
            errors,
            started: Instant::now(),
            timeout: if action == "login" { 330 } else { 120 },
        })
    }
    pub fn poll(&mut self) -> Option<Result<Value, String>> {
        if self.started.elapsed().as_secs() > self.timeout {
            return Some(Err("Kobo 工作逾時，請稍後重試".into()));
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Err(_) => Some(Err("無法取得 Kobo 工作狀態".into())),
            Ok(Some(status)) => Some((|| {
                let meta = fs::metadata(&self.output).map_err(|e| e.to_string())?;
                if meta.len() > 16 * 1024 * 1024 {
                    return Err("Kobo 回應超過大小上限".into());
                }
                let raw = fs::read(&self.output).map_err(|e| e.to_string())?;
                let value: Value = serde_json::from_slice(&raw)
                    .map_err(|_| "Kobo bridge 未回傳有效 JSON；請確認已執行 npm ci".to_string())?;
                if !status.success() || value["ok"].as_bool() != Some(true) {
                    return Err(value["message"].as_str().unwrap_or("Kobo 工作失敗").into());
                }
                Ok(value)
            })()),
        }
    }
    pub fn wait(&mut self) -> Result<Value, String> {
        loop {
            if let Some(r) = self.poll() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.output);
        let _ = fs::remove_file(&self.errors);
    }
}
