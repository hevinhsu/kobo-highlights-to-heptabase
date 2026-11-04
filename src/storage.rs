use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub struct Paths {
    pub app: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub initialized: bool,
}
impl Paths {
    pub fn defaults(settings: &HashMap<String, String>) -> Result<Self, String> {
        Self::read(settings, false)
    }
    pub fn load(settings: &HashMap<String, String>) -> Result<Self, String> {
        Self::read(settings, true)
    }
    fn read(settings: &HashMap<String, String>, read_config: bool) -> Result<Self, String> {
        let app = match settings.get("KOBO_APP_DIR").filter(|s| !s.is_empty()) {
            Some(p) => absolute(Path::new(p))?,
            None => PathBuf::from(std::env::var_os("HOME").ok_or("無法取得 HOME")?)
                .join("Library/Application Support/kobo-heptabase"),
        };
        let config = app.join("config.json");
        let config_bytes = if read_config {
            fs::read(&config)
        } else {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        };
        let (data, initialized) = match config_bytes {
            Ok(raw) => {
                let value: serde_json::Value = serde_json::from_slice(&raw)
                    .map_err(|_| "config.json 格式錯誤；請以 init 重新設定")?;
                if value["version"].as_u64() != Some(1) {
                    return Err("config.json 版本不支援；請先保留檔案再以 init 重新設定".into());
                }
                let data = PathBuf::from(
                    value["data_dir"]
                        .as_str()
                        .ok_or("config.json 缺少 data_dir")?,
                );
                if !data.is_absolute() {
                    return Err("config.json 的 data_dir 必須為絕對路徑".into());
                }
                (data, true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (app.join("data"), false),
            Err(e) => return Err(format!("無法讀取設定：{e}")),
        };
        Ok(Self {
            app,
            config,
            data,
            initialized,
        })
    }
    /// Change the configured root only. Existing exports are never deleted or moved.
    pub fn initialize(&self, requested: Option<&Path>) -> Result<PathBuf, String> {
        let data = absolute(requested.unwrap_or(&self.app.join("data")))?;
        private_dir(&self.app)?;
        private_dir(&data)?;
        private_dir(&data.join("books"))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let temp = self
            .app
            .join(format!(".config-{}-{stamp}.tmp", std::process::id()));
        let result = (|| {
            let mut options = fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp).map_err(|e| e.to_string())?;
            let raw = serde_json::to_vec_pretty(&json!({"version":1,"data_dir":data}))
                .map_err(|e| e.to_string())?;
            file.write_all(&raw)
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
            fs::rename(&temp, &self.config).map_err(|e| format!("無法更新設定：{e}"))?;
            Ok(data)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
pub fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("資料目錄不得為空".into());
    }
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        Ok(std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path))
    }
}
pub fn private_dir(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|e| format!("無法建立應用程式資料目錄：{e}"))
}
