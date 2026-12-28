//! Shared application state.

use crate::adapters::AdapterRegistry;
use crate::config::Settings;
use crate::events::EventBus;
use crate::scheduler::Orchestrator;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Instant;

pub struct AppState {
    pub settings: Settings,
    pub pool: SqlitePool,
    pub bus: EventBus,
    pub registry: Arc<AdapterRegistry>,
    pub orchestrator: Arc<Orchestrator>,
    pub http: reqwest::Client,
    pub started: Instant,
}
