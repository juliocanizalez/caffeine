use std::time::{Duration, Instant};

use crate::domain::models::{JiggleConfig, SessionInfo};
use crate::domain::ports::{
    BatteryMonitor, IdleDetector, Jiggler, PowerGuard, PowerManager, StatusRepository,
};
use crate::duration;

pub struct CaffeineService {
    power: Box<dyn PowerManager>,
    idle: Box<dyn IdleDetector>,
    jiggler: Box<dyn Jiggler>,
    repo: Box<dyn StatusRepository>,
    battery: Box<dyn BatteryMonitor>,

    guard: Option<Box<dyn PowerGuard>>,
    expiry: Option<Instant>,
    prevent_display: bool,
    pub jiggle_enabled: bool,
    claude_mode: bool,
    jiggle_config: JiggleConfig,
    last_jiggle: Option<Instant>,
    battery_threshold: u8,
    tick_count: u32,

    pid: u32,
}

impl CaffeineService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        power: Box<dyn PowerManager>,
        idle: Box<dyn IdleDetector>,
        jiggler: Box<dyn Jiggler>,
        repo: Box<dyn StatusRepository>,
        battery: Box<dyn BatteryMonitor>,
        prevent_display: bool,
        jiggle_enabled: bool,
        battery_threshold: u8,
        pid: u32,
    ) -> Self {
        Self {
            power,
            idle,
            jiggler,
            repo,
            battery,
            guard: None,
            expiry: None,
            prevent_display,
            jiggle_enabled,
            claude_mode: false,
            jiggle_config: JiggleConfig::default(),
            last_jiggle: None,
            battery_threshold,
            tick_count: 0,
            pid,
        }
    }

    pub fn is_active(&self) -> bool {
        self.guard.is_some()
    }

    pub fn claude_mode(&self) -> bool {
        self.claude_mode
    }

    pub fn set_claude_mode(&mut self, enabled: bool) {
        self.claude_mode = enabled;
        self.last_jiggle = None;
        if self.is_active() {
            self.acquire();
        }
    }

    fn keeps_display_awake(&self) -> bool {
        self.prevent_display && !self.claude_mode
    }

    fn jiggles(&self) -> bool {
        self.jiggle_enabled && !self.claude_mode
    }

    fn acquire(&mut self) {
        self.guard = self
            .power
            .acquire(self.keeps_display_awake())
            .map_err(|e| eprintln!("caffeine: {e}"))
            .ok();
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.expiry.map(|e| {
            e.checked_duration_since(Instant::now())
                .unwrap_or(Duration::ZERO)
        })
    }

    pub fn status_text(&self) -> String {
        if !self.is_active() {
            return "Inactive".into();
        }
        let label = if self.claude_mode {
            "Claude mode"
        } else {
            "Active"
        };
        match self.expiry {
            None => format!("{label} · indefinite"),
            Some(e) => {
                let rem = e
                    .checked_duration_since(Instant::now())
                    .unwrap_or(Duration::ZERO);
                format!("{label} · {} remaining", duration::fmt(rem))
            }
        }
    }

    pub fn activate(&mut self, dur: Option<Duration>) {
        self.acquire();
        self.expiry = dur.map(|d| Instant::now() + d);
    }

    pub fn deactivate(&mut self) {
        self.guard = None;
        self.expiry = None;
        self.last_jiggle = None;
    }

    /// Check expiry and battery threshold every tick.
    pub fn tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);

        if let Some(rem) = self.remaining()
            && rem.is_zero()
        {
            self.deactivate();
            self.repo.delete();
            return;
        }

        // Check battery every 60 ticks (~30 s at 500 ms tick rate).
        if self.is_active()
            && self.battery_threshold > 0
            && self.tick_count.is_multiple_of(60)
            && let Some(pct) = self.battery.battery_percent()
            && pct < self.battery_threshold
        {
            eprintln!(
                "caffeine: deactivating — battery at {pct}% (threshold {}%)",
                self.battery_threshold
            );
            self.deactivate();
            self.repo.delete();
        }
    }

    pub fn set_jiggle_enabled(&mut self, enabled: bool) {
        self.jiggle_enabled = enabled;
        if !enabled {
            self.last_jiggle = None;
        }
    }

    /// Run jiggle logic if conditions are met (idle long enough, interval elapsed).
    pub fn maybe_jiggle(&mut self) {
        if !self.jiggles() || !self.is_active() {
            return;
        }
        let idle = self.idle.idle_seconds();
        let due = self
            .last_jiggle
            .map(|t| t.elapsed().as_secs() >= self.jiggle_config.interval_secs)
            .unwrap_or(true);
        if idle >= self.jiggle_config.idle_threshold_secs && due {
            self.jiggler.jiggle();
            self.last_jiggle = Some(Instant::now());
        }
    }

    /// Write the current state to the IPC status file.
    pub fn sync_status(&self) {
        if !self.is_active() {
            self.repo.delete();
            return;
        }
        let now = self.repo.now_secs();
        let expiry = self.expiry.map(|e| {
            let rem = e.checked_duration_since(Instant::now()).unwrap_or_default();
            now + rem.as_secs()
        });
        self.repo.write(&SessionInfo {
            pid: self.pid,
            expiry,
            prevent_display: self.keeps_display_awake(),
            jiggle: self.jiggles(),
            claude_mode: self.claude_mode,
        });
    }

    /// Deactivate and remove the status file — call before process exit.
    pub fn shutdown(&mut self) {
        self.deactivate();
        self.repo.delete();
    }
}
