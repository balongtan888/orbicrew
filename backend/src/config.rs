//! Runtime configuration for OrbiCrew (all settings via environment variables).

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub database_url: String,
    pub secret_key: String,
    pub auth_enabled: bool,
    pub admin_user: String,
    pub admin_password: String,
    pub plugins_dir: PathBuf,
    pub frontend_dist: PathBuf,
    pub workspace_root: PathBuf,
    pub default_timeout_sec: i64,
    pub default_max_retries: i64,
    pub planner_base_url: Option<String>,
    pub planner_api_key: Option<String>,
    pub planner_model: Option<String>,
    pub host: String,
    pub port: u16,
    pub version: String,
}

fn env_or(name: &str, default: impl Into<String>) -> String {
    std::env::var(name).unwrap_or_else(|_| default.into())
}

fn env_bool(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR points to <repo>/backend at compile time; keep working for local dev.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or(manifest)
}

fn load_or_create_secret(data_dir: &PathBuf) -> String {
    if let Ok(v) = std::env::var("ORBICREW_SECRET_KEY") {
        if !v.trim().is_empty() {
            return v;
        }
    }
    let file = data_dir.join(".secret_key");
    if let Ok(v) = std::fs::read_to_string(&file) {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return v;
        }
    }
    let _ = std::fs::create_dir_all(data_dir);
    let key = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let _ = std::fs::write(&file, &key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
    key
}

impl Settings {
    pub fn load() -> Self {
        let root = repo_root();
        let data_dir = std::env::var("ORBICREW_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| root.join("data"));
        let _ = std::fs::create_dir_all(&data_dir);
        let database_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| format!("sqlite://{}", data_dir.join("orbicrew.db").display()));
        let workspace_root = std::env::var("ORBICREW_WORKSPACE_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| data_dir.join("workspaces"));
        let _ = std::fs::create_dir_all(&workspace_root);
        let plugins_dir = std::env::var("ORBICREW_PLUGINS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| root.join("plugins"));
        let frontend_dist = std::env::var("ORBICREW_FRONTEND_DIST")
            .map(PathBuf::from)
            .unwrap_or_else(|_| root.join("frontend").join("dist"));

        Settings {
            secret_key: load_or_create_secret(&data_dir),
            data_dir,
            database_url,
            auth_enabled: env_bool("ORBICREW_AUTH_ENABLED", false),
            admin_user: env_or("ORBICREW_ADMIN_USER", "admin"),
            admin_password: env_or("ORBICREW_ADMIN_PASSWORD", "orbicrew"),
            plugins_dir,
            frontend_dist,
            workspace_root,
            default_timeout_sec: env_or("ORBICREW_DEFAULT_TIMEOUT", "600")
                .parse()
                .unwrap_or(600),
            default_max_retries: env_or("ORBICREW_DEFAULT_RETRIES", "1").parse().unwrap_or(1),
            planner_base_url: std::env::var("ORBICREW_PLANNER_BASE_URL")
                .ok()
                .filter(|s| !s.is_empty()),
            planner_api_key: std::env::var("ORBICREW_PLANNER_API_KEY")
                .ok()
                .filter(|s| !s.is_empty()),
            planner_model: std::env::var("ORBICREW_PLANNER_MODEL")
                .ok()
                .filter(|s| !s.is_empty()),
            host: env_or("ORBICREW_HOST", "0.0.0.0"),
            port: env_or("ORBICREW_PORT", "8000").parse().unwrap_or(8000),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    pub fn planner_configured(&self) -> bool {
        self.planner_base_url.is_some() && self.planner_model.is_some()
    }

    /// Resolve a sqlite file path out of a `sqlite://...` URL or plain path.
    pub fn sqlite_path(&self) -> PathBuf {
        let raw = self.database_url.trim();
        let raw = raw.strip_prefix("sqlite://").unwrap_or(raw);
        let raw = raw.strip_prefix("sqlite:").unwrap_or(raw);
        PathBuf::from(raw)
    }
}
