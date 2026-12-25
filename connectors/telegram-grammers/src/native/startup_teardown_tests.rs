use super::*;
use std::{net::{TcpListener,TcpStream},sync::atomic::{AtomicBool,Ordering},time::Duration};

#[tokio::test(start_paused = true)]
async fn explicit_verify_failure_closes_listener_and_bounds_pending_native_teardown() {
    // No provider connection or sender pool runner. The verification error
    // and unrelated transport task teardown are independently controlled.
    let pool=SenderPool::with_configuration(Arc::new(MemorySession::default()),1,Default::default());
    let (requests,receiver)=tokio::sync::mpsc::channel(1);
    let (verify_tx,verify_rx)=tokio::sync::oneshot::channel();
    verify_tx.send(Err("synthetic original verification error")).unwrap();
    let (finish_tx,finish_rx)=tokio::sync::oneshot::channel::<()>();
    let done=Arc::new(AtomicBool::new(false));
    let task_done=done.clone();
    let task=tokio::spawn(async move {
        drop(receiver);
        let _=finish_rx.await;
        task_done.store(true,Ordering::SeqCst);
        Ok(())
    });
    let running=RunningClient { quit:pool.handle.thin.clone(),task:Some(task),result:Some(verify_rx),requests };
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let (closed_tx,mut closed_rx)=tokio::sync::oneshot::channel::<()>();
    let startup=confirm_verified_start(running,move || {
        drop(listener);
        closed_tx.send(()).unwrap();
    });
    tokio::pin!(startup);
    tokio::select! {
        _=&mut startup=>panic!("startup returned without waiting for held teardown"),
        closed=&mut closed_rx=>closed.unwrap(),
        _=tokio::time::sleep(Duration::from_secs(1))=>panic!("explicit verification failure did not close the listener promptly"),
    }
    assert!(TcpStream::connect_timeout(&address,Duration::from_millis(100)).is_err());
    assert!(!done.load(Ordering::SeqCst),"transport task must still be pending");
    let start=tokio::time::Instant::now();
    let result=tokio::time::timeout(Duration::from_secs(4),&mut startup).await;
    assert!(matches!(result,Ok(Err("synthetic original verification error"))),
        "confirmed verification error never returned through bounded teardown");
    assert!(start.elapsed()<=Duration::from_secs(3));
    assert!(!done.load(Ordering::SeqCst),"bounded return must not claim transport teardown succeeded");
    finish_tx.send(()).unwrap();
}
