use crate::{discovery::valid, maps::Result};

fn fresh(point: [f64; 2], age: f64) -> Result<[f64; 2]> {
    if valid(point) && (0.0..=120.).contains(&age) {
        Ok(point)
    } else {
        Err("No recent location. Browse maps or try again.".into())
    }
}

pub async fn request(simulation: bool) -> Result<[f64; 2]> {
    if simulation {
        let input = std::env::var("MOVENDO_LOCATION").unwrap_or_else(|_| "5.12 52.09 0".into());
        let values: Vec<_> = input
            .split_whitespace()
            .map(|s| s.parse::<f64>().unwrap_or(f64::NAN))
            .collect();
        return match values.as_slice() {
            &[x, y, age] => fresh([x, y], age),
            _ => Err("Location unavailable. Browse maps instead.".into()),
        };
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    return mobile::request().await;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Err("Location requires a phone or desktop simulation.".into())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod mobile {
    use super::*;
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    type Reply = oneshot::Sender<([f64; 2], f64)>;
    static RESPONSE: Mutex<Option<Reply>> = Mutex::new(None);
    #[cfg(target_os = "android")]
    static REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub async fn request() -> Result<[f64; 2]> {
        let (send, recv) = oneshot::channel();
        *RESPONSE.lock().unwrap() = Some(send);
        #[cfg(target_os = "android")]
        REQUEST.store(true, std::sync::atomic::Ordering::Release);
        #[cfg(target_os = "ios")]
        unsafe {
            unsafe extern "C" {
                fn movendo_locate();
            }
            movendo_locate();
        }
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), recv).await;
        RESPONSE.lock().unwrap().take();
        #[cfg(target_os = "android")]
        REQUEST.store(false, std::sync::atomic::Ordering::Release);
        match result {
            Ok(Ok((point, age))) => fresh(point, age),
            _ => Err("Location timed out. Browse maps or try again.".into()),
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn movendo_fix(x: f64, y: f64, age: f64) {
        if let Some(tx) = RESPONSE.lock().unwrap().take() {
            let _ = tx.send(([x, y], age));
        }
    }
    #[cfg(target_os = "android")]
    #[unsafe(no_mangle)]
    extern "system" fn Java_com_movendo_connect_Launcher_requested(
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
    ) -> u8 {
        REQUEST.swap(false, std::sync::atomic::Ordering::AcqRel) as u8
    }
    #[cfg(target_os = "android")]
    #[unsafe(no_mangle)]
    extern "system" fn Java_com_movendo_connect_Launcher_fix(
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
        x: f64,
        y: f64,
        age: f64,
    ) {
        movendo_fix(x, y, age);
    }
}

#[tokio::test]
async fn stale_denied_and_valid() {
    assert!(fresh([0., 0.], 121.).is_err());
    assert!(fresh([0., 0.], -1.).is_err());
    assert_eq!(fresh([5., 52.], 0.).unwrap(), [5., 52.]);
}
