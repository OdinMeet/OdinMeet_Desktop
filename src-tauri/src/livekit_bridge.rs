use std::{
    borrow::Cow,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures_util::StreamExt;
use livekit::{
    options::TrackPublishOptions,
    prelude::*,
    webrtc::{
        audio_frame::AudioFrame,
        audio_source::native::NativeAudioSource,
        audio_stream::native::NativeAudioStream,
        prelude::{AudioSourceOptions, RtcAudioTrack, VideoBuffer},
        video_frame::VideoFormatType,
        video_stream::native::NativeVideoStream,
    },
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::{sync::Mutex, task::JoinHandle};

const SAMPLE_RATE: u32 = 48_000;
const NUM_CHANNELS: u32 = 1;
const FRAME_SAMPLES_10MS: usize = 480;

#[derive(Debug, Clone, Serialize)]
pub struct NativeParticipantInfo {
    pub identity: String,
    pub name: String,
    pub is_local: bool,
    pub is_mic_muted: bool,
    pub is_cam_muted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeVideoFrameEvent {
    pub participant_identity: String,
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub rgba_b64: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeRoomState {
    pub connected: bool,
    pub participants: Vec<NativeParticipantInfo>,
}

struct ActiveSession {
    room: Arc<Room>,
    tasks: Vec<JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
    mic_stop: Option<Arc<AtomicBool>>,
    mic_pub_sid: Option<TrackSid>,
}

#[derive(Default)]
pub struct LiveKitManager {
    session: Mutex<Option<ActiveSession>>,
}

fn snapshot_participants(room: &Room) -> Vec<NativeParticipantInfo> {
    let mut list = Vec::new();
    let lp = room.local_participant();
    let mut local_mic_muted = true;
    let mut local_cam_muted = true;
    for (_, pub_) in lp.track_publications() {
        match pub_.source() {
            TrackSource::Microphone => local_mic_muted = pub_.is_muted(),
            TrackSource::Camera => local_cam_muted = pub_.is_muted(),
            _ => {}
        }
    }
    list.push(NativeParticipantInfo {
        identity: lp.identity().to_string(),
        name: lp.name().to_string(),
        is_local: true,
        is_mic_muted: local_mic_muted,
        is_cam_muted: local_cam_muted,
    });

    for (_, rp) in room.remote_participants() {
        let mut mic_muted = true;
        let mut cam_muted = true;
        for (_, pub_) in rp.track_publications() {
            match pub_.source() {
                TrackSource::Microphone => mic_muted = pub_.is_muted(),
                TrackSource::Camera => cam_muted = pub_.is_muted(),
                _ => {}
            }
        }
        list.push(NativeParticipantInfo {
            identity: rp.identity().to_string(),
            name: rp.name().to_string(),
            is_local: false,
            is_mic_muted: mic_muted,
            is_cam_muted: cam_muted,
        });
    }
    list
}

fn spawn_audio_playback(track: RtcAudioTrack, stop_flag: Arc<AtomicBool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let (tx, rx) = std::sync::mpsc::sync_channel::<i16>(SAMPLE_RATE as usize);
        let thread_stop = stop_flag.clone();

        std::thread::spawn(move || {
            let host = cpal::default_host();
            let Some(device) = host.default_output_device() else {
                eprintln!("[livekit_bridge] no default audio output device available");
                return;
            };
            let config = cpal::StreamConfig {
                channels: NUM_CHANNELS as u16,
                sample_rate: cpal::SampleRate(SAMPLE_RATE),
                buffer_size: cpal::BufferSize::Default,
            };
            let stream = match device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    for sample in data.iter_mut() {
                        *sample = rx.try_recv().unwrap_or(0);
                    }
                },
                |err| eprintln!("[livekit_bridge] audio output stream error: {err}"),
                None,
            ) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("[livekit_bridge] failed to build output stream: {err}");
                    return;
                }
            };
            if let Err(err) = stream.play() {
                eprintln!("[livekit_bridge] failed to start output stream: {err}");
                return;
            }
            while !thread_stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
        });

        let mut stream = NativeAudioStream::new(track, SAMPLE_RATE as i32, NUM_CHANNELS as i32);
        while let Some(frame) = stream.next().await {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            for &s in frame.data.iter() {
                let _ = tx.try_send(s);
            }
        }
    })
}

fn spawn_video_emitter(
    app: AppHandle,
    identity: String,
    source: String,
    track: livekit::webrtc::prelude::RtcVideoTrack,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut stream = NativeVideoStream::new(track);
        let min_interval = Duration::from_millis(80); // ~12 fps cap for smooth IPC
        let mut last_emit = Instant::now() - min_interval;

        while let Some(frame) = stream.next().await {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            if last_emit.elapsed() < min_interval {
                continue;
            }
            last_emit = Instant::now();

            let buffer = frame.buffer;
            let src_w = buffer.width();
            let src_h = buffer.height();
            if src_w == 0 || src_h == 0 {
                continue;
            }

            let max_dim: u32 = 360;
            let (dst_w, dst_h) = if src_w > max_dim || src_h > max_dim {
                if src_w >= src_h {
                    let h = ((src_h as u64 * max_dim as u64) / src_w as u64).max(2) as u32;
                    (max_dim & !1, h & !1)
                } else {
                    let w = ((src_w as u64 * max_dim as u64) / src_h as u64).max(2) as u32;
                    (w & !1, max_dim & !1)
                }
            } else {
                (src_w, src_h)
            };
            let dst_w = dst_w.clamp(2, max_dim);
            let dst_h = dst_h.clamp(2, max_dim);

            let Some(buf_len) = (dst_w as usize)
                .checked_mul(dst_h as usize)
                .and_then(|px| px.checked_mul(4))
            else {
                continue;
            };
            if buf_len > (max_dim as usize * max_dim as usize * 4) {
                continue;
            }
            let mut rgba = vec![0u8; buf_len];
            buffer.to_argb(
                VideoFormatType::ABGR,
                &mut rgba,
                dst_w * 4,
                dst_w as i32,
                dst_h as i32,
            );

            let event = NativeVideoFrameEvent {
                participant_identity: identity.clone(),
                source: source.clone(),
                width: dst_w,
                height: dst_h,
                rgba_b64: BASE64.encode(&rgba),
            };
            let _ = app.emit("lk://video_frame", event);
        }
    })
}

async fn cleanup_session(session: ActiveSession) {
    session.stop_flag.store(true, Ordering::Relaxed);
    if let Some(mic_stop) = session.mic_stop {
        mic_stop.store(true, Ordering::Relaxed);
    }
    for task in session.tasks {
        task.abort();
    }
    let _ = session.room.close().await;
}

#[tauri::command]
pub async fn lk_connect(
    app: AppHandle,
    state: State<'_, LiveKitManager>,
    url: String,
    token: String,
) -> Result<Vec<NativeParticipantInfo>, String> {
    let trimmed_url = url.trim();
    let allowed_url = trimmed_url.starts_with("wss://")
        || (cfg!(debug_assertions)
            && (trimmed_url.starts_with("ws://localhost")
                || trimmed_url.starts_with("ws://127.0.0.1")));
    if !allowed_url || trimmed_url.len() > 512 {
        return Err("LiveKit server URL must use wss://".to_string());
    }
    if token.trim().is_empty() || token.len() > 8192 {
        return Err("Invalid LiveKit access token".to_string());
    }

    if let Some(old) = state.session.lock().await.take() {
        cleanup_session(old).await;
    }

    let mut options = RoomOptions::default();
    options.auto_subscribe = true;

    let (room, mut events) = Room::connect(&url, &token, options)
        .await
        .map_err(|e| format!("Failed to connect to LiveKit room: {e}"))?;

    let room = Arc::new(room);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let initial_participants = snapshot_participants(&room);

    let event_app = app.clone();
    let event_room = room.clone();
    let event_stop = stop_flag.clone();

    let event_task = tokio::spawn(async move {
        let mut child_tasks: Vec<JoinHandle<()>> = Vec::new();

        while let Some(event) = events.recv().await {
            if event_stop.load(Ordering::Relaxed) {
                break;
            }
            match event {
                RoomEvent::ParticipantConnected(_) => {
                    for p in snapshot_participants(&event_room) {
                        let _ = event_app.emit("lk://participant_connected", p);
                    }
                }
                RoomEvent::ParticipantDisconnected(rp) => {
                    let _ = event_app.emit(
                        "lk://participant_disconnected",
                        serde_json::json!({ "identity": rp.identity().to_string() }),
                    );
                }
                RoomEvent::TrackSubscribed {
                    track,
                    publication,
                    participant,
                } => {
                    match track {
                        RemoteTrack::Audio(audio_track) => {
                            let h = spawn_audio_playback(
                                audio_track.rtc_track(),
                                event_stop.clone(),
                            );
                            child_tasks.push(h);
                        }
                        RemoteTrack::Video(video_track) => {
                            let source = format!("{:?}", publication.source()).to_lowercase();
                            let h = spawn_video_emitter(
                                event_app.clone(),
                                participant.identity().to_string(),
                                source,
                                video_track.rtc_track(),
                                event_stop.clone(),
                            );
                            child_tasks.push(h);
                        }
                    }
                    for p in snapshot_participants(&event_room) {
                        let _ = event_app.emit("lk://participant_connected", p);
                    }
                }
                RoomEvent::TrackMuted { .. }
                | RoomEvent::TrackUnmuted { .. }
                | RoomEvent::LocalTrackPublished { .. }
                | RoomEvent::LocalTrackUnpublished { .. } => {
                    for p in snapshot_participants(&event_room) {
                        let _ = event_app.emit("lk://participant_connected", p);
                    }
                }
                RoomEvent::ActiveSpeakersChanged { speakers } => {
                    let identities: Vec<String> = speakers
                        .into_iter()
                        .map(|s| s.identity().to_string())
                        .collect();
                    let _ = event_app.emit(
                        "lk://active_speakers",
                        serde_json::json!({ "identities": identities }),
                    );
                }
                RoomEvent::DataReceived { payload, topic, .. } => {
                    if let Ok(text) = String::from_utf8(payload.to_vec()) {
                        let _ = event_app.emit(
                            "lk://data_received",
                            serde_json::json!({
                                "topic": topic.unwrap_or_default(),
                                "payload": text,
                            }),
                        );
                    }
                }
                RoomEvent::Disconnected { .. } => {
                    let _ = event_app.emit("lk://disconnected", serde_json::json!({}));
                    break;
                }
                _ => {}
            }
        }

        for h in child_tasks {
            h.abort();
        }
    });

    let _ = app.emit(
        "lk://connected",
        serde_json::json!({ "participants": initial_participants }),
    );

    *state.session.lock().await = Some(ActiveSession {
        room,
        tasks: vec![event_task],
        stop_flag,
        mic_stop: None,
        mic_pub_sid: None,
    });

    Ok(initial_participants)
}

#[tauri::command]
pub async fn lk_disconnect(
    app: AppHandle,
    state: State<'_, LiveKitManager>,
) -> Result<(), String> {
    if let Some(session) = state.session.lock().await.take() {
        cleanup_session(session).await;
    }
    let _ = app.emit("lk://disconnected", serde_json::json!({}));
    Ok(())
}

#[tauri::command]
pub async fn lk_set_mic_enabled(
    state: State<'_, LiveKitManager>,
    enabled: bool,
) -> Result<(), String> {
    let mut guard = state.session.lock().await;
    let session = guard
        .as_mut()
        .ok_or_else(|| "Not connected to a LiveKit room.".to_string())?;

    if !enabled {
        if let Some(mic_stop) = session.mic_stop.take() {
            mic_stop.store(true, Ordering::Relaxed);
        }
        if let Some(sid) = session.mic_pub_sid.take() {
            let _ = session.room.local_participant().unpublish_track(&sid).await;
        }
        return Ok(());
    }

    if session.mic_pub_sid.is_some() {
        return Ok(());
    }

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "No microphone input device detected on this system.".to_string())?;

    let source = NativeAudioSource::new(
        AudioSourceOptions {
            echo_cancellation: true,
            noise_suppression: true,
            auto_gain_control: true,
        },
        SAMPLE_RATE,
        NUM_CHANNELS,
        100,
    );
    let track = LocalAudioTrack::create_audio_track("microphone", livekit::webrtc::prelude::RtcAudioSource::Native(source.clone()));
    let publication = session
        .room
        .local_participant()
        .publish_track(
            LocalTrack::Audio(track),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| format!("Failed to publish microphone track: {e}"))?;

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<i16>>(64);
    let mic_stop = Arc::new(AtomicBool::new(false));
    let thread_stop = mic_stop.clone();

    std::thread::spawn(move || {
        let config = cpal::StreamConfig {
            channels: NUM_CHANNELS as u16,
            sample_rate: cpal::SampleRate(SAMPLE_RATE),
            buffer_size: cpal::BufferSize::Default,
        };
        let mut pending: Vec<i16> = Vec::with_capacity(FRAME_SAMPLES_10MS * 2);
        let stream = match device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                pending.extend_from_slice(data);
                while pending.len() >= FRAME_SAMPLES_10MS {
                    let chunk: Vec<i16> = pending.drain(..FRAME_SAMPLES_10MS).collect();
                    let _ = tx.try_send(chunk);
                }
            },
            |err| eprintln!("[livekit_bridge] audio input stream error: {err}"),
            None,
        ) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[livekit_bridge] failed to build input stream: {err}");
                return;
            }
        };
        if let Err(err) = stream.play() {
            eprintln!("[livekit_bridge] failed to start input stream: {err}");
            return;
        }
        while !thread_stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let capture_task = tokio::spawn(async move {
        while let Some(samples) = rx.recv().await {
            let frame = AudioFrame {
                data: Cow::Owned(samples),
                sample_rate: SAMPLE_RATE,
                num_channels: NUM_CHANNELS,
                samples_per_channel: FRAME_SAMPLES_10MS as u32,
            };
            if source.capture_frame(&frame).await.is_err() {
                break;
            }
        }
    });

    session.mic_stop = Some(mic_stop);
    session.mic_pub_sid = Some(publication.sid());
    session.tasks.push(capture_task);
    Ok(())
}

#[tauri::command]
pub async fn lk_set_camera_enabled(
    _state: State<'_, LiveKitManager>,
    enabled: bool,
) -> Result<(), String> {
    if enabled {
        return Err(
            "Native Linux camera publishing is not yet available in this desktop build (audio & incoming video work).".to_string(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn lk_publish_data(
    state: State<'_, LiveKitManager>,
    topic: String,
    payload: String,
) -> Result<(), String> {
    let guard = state.session.lock().await;
    let session = guard
        .as_ref()
        .ok_or_else(|| "Not connected to a LiveKit room.".to_string())?;
    session
        .room
        .local_participant()
        .publish_data(DataPacket {
            payload: payload.into_bytes(),
            topic: Some(topic),
            reliable: true,
            destination_identities: Vec::new(),
        })
        .await
        .map_err(|e| format!("Failed to publish data packet: {e}"))
}

#[tauri::command]
pub async fn lk_get_state(state: State<'_, LiveKitManager>) -> Result<NativeRoomState, String> {
    let guard = state.session.lock().await;
    if let Some(session) = guard.as_ref() {
        Ok(NativeRoomState {
            connected: true,
            participants: snapshot_participants(&session.room),
        })
    } else {
        Ok(NativeRoomState {
            connected: false,
            participants: Vec::new(),
        })
    }
}
