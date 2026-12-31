use std::sync::{Arc, Mutex};

use caffeine::application::CaffeineService;
use caffeine::domain::models::SessionInfo;
use caffeine::domain::ports::{
    BatteryMonitor, IdleDetector, Jiggler, PowerGuard, PowerManager, StatusRepository,
};

#[derive(Default, Clone)]
struct Spy {
    display_requests: Arc<Mutex<Vec<bool>>>,
    jiggles: Arc<Mutex<u32>>,
    status: Arc<Mutex<Option<(bool, bool, bool)>>>,
}

struct Guard;
impl PowerGuard for Guard {}

impl PowerManager for Spy {
    fn acquire(&self, prevent_display: bool) -> Result<Box<dyn PowerGuard>, String> {
        self.display_requests.lock().unwrap().push(prevent_display);
        Ok(Box::new(Guard))
    }
}

impl IdleDetector for Spy {
    fn idle_seconds(&self) -> f64 {
        10_000.0
    }
}

impl Jiggler for Spy {
    fn jiggle(&self) {
        *self.jiggles.lock().unwrap() += 1;
    }
}

impl StatusRepository for Spy {
    fn write(&self, i: &SessionInfo) {
        *self.status.lock().unwrap() = Some((i.prevent_display, i.jiggle, i.claude_mode));
    }
    fn read(&self) -> Option<SessionInfo> {
        None
    }
    fn delete(&self) {}
    fn is_alive(&self, _pid: u32) -> bool {
        false
    }
    fn now_secs(&self) -> u64 {
        0
    }
}

impl BatteryMonitor for Spy {
    fn battery_percent(&self) -> Option<u8> {
        None
    }
    fn is_on_ac(&self) -> bool {
        true
    }
}

fn service(spy: &Spy) -> CaffeineService {
    CaffeineService::new(
        Box::new(spy.clone()),
        Box::new(spy.clone()),
        Box::new(spy.clone()),
        Box::new(spy.clone()),
        Box::new(spy.clone()),
        true,
        true,
        0,
        1,
    )
}

#[test]
fn lets_the_display_sleep_and_never_jiggles_in_claude_mode() {
    let spy = Spy::default();
    let mut service = service(&spy);

    service.set_claude_mode(true);
    service.activate(None);
    service.maybe_jiggle();
    service.sync_status();

    assert_eq!(*spy.display_requests.lock().unwrap(), [false]);
    assert_eq!(*spy.jiggles.lock().unwrap(), 0);
    assert_eq!(*spy.status.lock().unwrap(), Some((false, false, true)));
    assert_eq!(service.status_text(), "Claude mode · indefinite");
}

#[test]
fn restores_the_previous_settings_when_claude_mode_is_turned_off() {
    let spy = Spy::default();
    let mut service = service(&spy);
    service.activate(None);

    service.set_claude_mode(true);
    service.set_claude_mode(false);
    service.maybe_jiggle();

    assert_eq!(*spy.display_requests.lock().unwrap(), [true, false, true]);
    assert_eq!(*spy.jiggles.lock().unwrap(), 1);
}

#[test]
fn stays_stopped_when_claude_mode_is_toggled_while_inactive() {
    let spy = Spy::default();
    let mut service = service(&spy);

    service.set_claude_mode(true);

    assert!(!service.is_active());
    assert!(spy.display_requests.lock().unwrap().is_empty());
}
