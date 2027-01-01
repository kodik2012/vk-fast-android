//! AAudio output through CPAL 0.18 (Android 8.0+, API 26). The decoder/render
//! contract stays 48 kHz stereo F32; AAudio converts to the device's own
//! format and mix rate, and picks the buffer size (`BufferSize::Default`).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::{OutputStream, Request, SAMPLE_RATE, windows_channels::ChannelMapper};

const LOG: &str = "aaudio";
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(3);
const START_INTERVAL: Duration = Duration::from_millis(20);

pub(super) fn open(
    render: impl FnMut(&mut [f32]) + Send + 'static,
    on_error: impl Fn() + Send + Sync + 'static,
) -> Result<OutputStream, ()> {
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let (sender, receiver) = mpsc::sync_channel(1);
    let (stop_sender, stop_receiver) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("vk-aaudio".into())
        .spawn(move || {
            if run(render, on_error, worker_stop, &stop_receiver, &sender).is_err() {
                let _ = sender.try_send(Err(()));
            }
        })
        .map_err(|error| {
            crate::diagnostics::event(LOG, &format!("worker_spawn: {error}"));
        })?;
    let stream = OutputStream {
        stop,
        ask: Box::new(move |request| {
            if request == Request::Stop {
                // A thread that is gone no longer listens.
                let _ = stop_sender.send(());
            }
            true
        }),
        worker: Some(worker),
    };
    match receiver.recv_timeout(OPEN_TIMEOUT) {
        Ok(Ok(())) => Ok(stream),
        _ => {
            crate::diagnostics::event(LOG, "open_failed_or_timed_out");
            // Dropping it stops the thread and waits for it.
            Err(())
        }
    }
}

fn run(
    mut render: impl FnMut(&mut [f32]) + Send + 'static,
    on_error: impl Fn() + Send + Sync + 'static,
    stop: Arc<AtomicBool>,
    stop_requests: &Receiver<()>,
    ready: &SyncSender<Result<(), ()>>,
) -> Result<(), ()> {
    let host = cpal::host_from_id(cpal::HostId::AAudio).map_err(|error| {
        crate::diagnostics::event(LOG, &format!("host_open: {error}"));
    })?;
    let device = host.default_output_device().ok_or_else(|| {
        crate::diagnostics::event(LOG, "default_endpoint: not_available");
    })?;
    let native = device.default_output_config().map_err(|error| {
        crate::diagnostics::event(
            LOG,
            &format!("default_config: kind={:?} detail={error}", error.kind()),
        );
    })?;
    let channels = native.channels();
    crate::diagnostics::event(
        LOG,
        &format!(
            "selected_endpoint channels={channels} mix_rate_khz={:.3} mix_format={:?} output_rate_khz=48.000 output_format=f32",
            f64::from(native.sample_rate()) / 1000.0,
            native.sample_format()
        ),
    );
    let mut mapper = ChannelMapper::new(channels).ok_or_else(|| {
        crate::diagnostics::event(LOG, "channel_mapping: unsupported_channel_count");
    })?;
    // AAudio supports F32 and I16 for output; the app always renders F32 and
    // asks AAudio for the device's channel count at the decoder's 48 kHz.
    // AAudio resamples to the hardware mix rate when they differ.
    let config = cpal::StreamConfig {
        channels,
        sample_rate: SAMPLE_RATE,
        buffer_size: cpal::BufferSize::Default,
    };
    let started = Arc::new(AtomicBool::new(false));
    let render_stop = stop.clone();
    let callback_started = started.clone();
    let error_stop = stop.clone();
    let on_error = Arc::new(on_error);
    let callback_error = on_error.clone();
    let data_callback = move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
        if render_stop.load(Ordering::Acquire) {
            data.fill(0.0);
        } else {
            mapper.render(data, &mut render);
            callback_started.store(true, Ordering::Release);
        }
    };
    let error_callback = move |error: cpal::Error| {
        if !error_stop.load(Ordering::Acquire) {
            crate::diagnostics::event(
                LOG,
                &format!("stream_error: kind={:?} detail={error}", error.kind()),
            );
            callback_error();
        }
    };
    let stream = device
        .build_output_stream::<f32, _, _>(config, data_callback, error_callback, None)
        .map_err(|error| {
            crate::diagnostics::event(
                LOG,
                &format!("stream_build: kind={:?} detail={error}", error.kind()),
            );
        })?;
    if stop.load(Ordering::Acquire) {
        return Err(());
    }
    stream.play().map_err(|error| {
        crate::diagnostics::event(
            LOG,
            &format!(
                "stream_play_request: kind={:?} detail={error}",
                error.kind()
            ),
        );
    })?;
    let deadline = Instant::now() + START_TIMEOUT;
    while !started.load(Ordering::Acquire) {
        if stop.load(Ordering::Acquire) {
            return Err(());
        }
        if Instant::now() >= deadline {
            crate::diagnostics::event(LOG, "stream_start_timeout: no_output_callback");
            return Err(());
        }
        thread::sleep(START_INTERVAL);
    }
    crate::diagnostics::event(LOG, "stream_started: output_callback_confirmed");
    let _ = ready.try_send(Ok(()));
    // Sleep until the owner drops the OutputStream or the Activity ends. A
    // runtime AAudio error is reported once through `on_error`; the stream is
    // then rebuilt by the player as on the other backends.
    while stop_requests
        .recv_timeout(Duration::from_millis(250))
        .is_err()
    {
        if stop.load(Ordering::Acquire) {
            break;
        }
    }
    let _ = stream.pause();
    Ok(())
}
