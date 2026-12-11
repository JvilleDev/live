//! One phone's WebRTC connection: a thread for the network and one for decoding.

use crate::{Slot, tune};
use openh264::{decoder::Decoder, formats::YUVSource};
use std::{
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};
use str0m::{
    Candidate, Event, Input, Output, Rtc, RtcConfig,
    change::SdpOffer,
    channel::ChannelId,
    format::CodecExtra,
    media::{KeyframeRequestKind, MediaKind, Mid},
    net::{DatagramRecv, Protocol, Receive},
    rtp::{Extension, ExtensionMap},
};

/// A connection with nothing arriving for this long is over.
const SILENCE: Duration = Duration::from_secs(20);
/// Frames waiting for the decoder; more means it cannot keep up.
const QUEUED: usize = 8;
const KEYFRAME_EVERY: Duration = Duration::from_millis(500);
const MAX_SIDE: usize = 4096;

/// Accept the page's offer, start receiving, and return the answer. It replaces any earlier
/// connection of the same link.
pub(crate) fn answer(slot: &Arc<Slot>, offer: &str) -> Result<String, String> {
    let offer = SdpOffer::from_sdp_string(offer).map_err(|e| e.to_string())?;
    let ip = crate::lan_ip().ok_or("this computer is not on a network")?;
    let socket = UdpSocket::bind(SocketAddr::new(ip, 0)).map_err(|e| e.to_string())?;
    let address = socket.local_addr().map_err(|e| e.to_string())?;

    // Without the orientation extension the phone turns the picture itself before encoding.
    let mut extensions = ExtensionMap::empty();
    extensions.set(2, Extension::AbsoluteSendTime);
    extensions.set(3, Extension::TransportSequenceNumber);
    extensions.set(4, Extension::RtpMid);
    extensions.set(10, Extension::RtpStreamId);
    extensions.set(11, Extension::RepairedRtpStreamId);
    let mut config = RtcConfig::new().set_ice_lite(true).clear_codecs().set_extension_map(extensions);
    // The baseline profiles, which the decoder handles, at a level that allows 1080p.
    config.codec_config().add_h264(108.into(), Some(109.into()), true, 0x42e028);
    config.codec_config().add_h264(127.into(), Some(121.into()), true, 0x420028);
    let mut rtc = config.build(Instant::now());
    rtc.add_local_candidate(Candidate::host(address, "udp").map_err(|e| e.to_string())?);
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| e.to_string())?;

    let (frames, queue) = sync_channel(QUEUED);
    let broken = Arc::new(AtomicBool::new(false));
    let id = slot.session.fetch_add(1, Ordering::SeqCst) + 1;
    *slot.controls.lock().unwrap() = None;
    let (weak, damaged) = (Arc::downgrade(slot), broken.clone());
    std::thread::Builder::new()
        .name("live-cam-decode".into())
        .spawn(move || decode(queue, weak, id, &damaged))
        .map_err(|e| e.to_string())?;
    let weak = Arc::downgrade(slot);
    std::thread::Builder::new()
        .name("live-cam-rtc".into())
        .spawn(move || {
            if let Err(e) = receive(rtc, socket, address, weak, id, frames, &broken) {
                tracing::warn!(error = %e, "camera connection lost");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(answer.to_sdp_string())
}

struct Picture {
    data: Arc<[u8]>,
    keyframe: bool,
}

/// Runs the connection until the phone is gone, a newer one arrives or the source is removed.
fn receive(
    mut rtc: Rtc,
    socket: UdpSocket,
    address: SocketAddr,
    slot: Weak<Slot>,
    id: u64,
    frames: SyncSender<Picture>,
    broken: &AtomicBool,
) -> Result<(), String> {
    let mut buffer = vec![0u8; 2000];
    let mut heard = Instant::now();
    let mut video: Option<Mid> = None;
    // Nothing can be decoded before a keyframe, or after a gap until the next one.
    let mut waiting = true;
    let mut asked: Option<Instant> = None;
    // The data channel for camera settings, and the version of them it has been sent.
    let mut remote: Option<ChannelId> = None;
    let mut sent: Option<u64> = None;
    loop {
        let Some(current) = slot.upgrade().filter(|s| s.session.load(Ordering::SeqCst) == id) else { return Ok(()) };
        let version = current.tune_version.load(Ordering::Acquire);
        if let Some(channel) = remote.filter(|_| sent != Some(version)) {
            if let Some(mut channel) = rtc.channel(channel) {
                let message = current.tune.lock().unwrap().message();
                // Not accepted while the channel is busy; sent again then.
                if channel.write(false, message.as_bytes()).map_err(|e| e.to_string())? {
                    sent = Some(version);
                }
            }
        }
        if !rtc.is_alive() || heard.elapsed() > SILENCE {
            return Ok(());
        }
        waiting |= broken.swap(false, Ordering::SeqCst);
        if let Some(mid) = video.filter(|_| waiting && asked.is_none_or(|at| at.elapsed() >= KEYFRAME_EVERY)) {
            // Refused until the phone's stream is known; asked again shortly.
            if let Some(mut writer) = rtc.writer(mid) {
                let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
            }
            asked = Some(Instant::now());
        }
        let until = match rtc.poll_output().map_err(|e| e.to_string())? {
            Output::Timeout(at) => at,
            Output::Transmit(t) => {
                // A lost packet is dealt with by the protocol.
                let _ = socket.send_to(&t.contents, t.destination);
                continue;
            }
            Output::Event(event) => {
                match event {
                    Event::Connected => tracing::info!("phone camera connected"),
                    Event::ChannelOpen(channel, label) if label == "controls" => (remote, sent) = (Some(channel), None),
                    Event::ChannelClose(channel) if Some(channel) == remote => remote = None,
                    Event::ChannelData(data) if Some(data.id) == remote => {
                        if let Some(list) = tune::controls(&data.data) {
                            *current.controls.lock().unwrap() = Some(Arc::new(list));
                        }
                    }
                    Event::MediaAdded(media) if media.kind == MediaKind::Video => video = Some(media.mid),
                    Event::MediaData(media) if Some(media.mid) == video => {
                        let keyframe = matches!(media.codec_extra, CodecExtra::H264(h) if h.is_keyframe);
                        waiting |= !media.contiguous;
                        if keyframe {
                            waiting = false;
                        }
                        if !waiting {
                            match frames.try_send(Picture { data: media.data.clone(), keyframe }) {
                                Ok(()) => {}
                                Err(TrySendError::Full(_)) => waiting = true,
                                Err(TrySendError::Disconnected(_)) => return Err("the decoder stopped".into()),
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
        };
        // Short, so that a removed source is noticed.
        let wait = until.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(100));
        socket.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
        let input = match socket.recv_from(&mut buffer) {
            Ok((n, source)) => match DatagramRecv::try_from(&buffer[..n]) {
                Ok(contents) => {
                    heard = Instant::now();
                    Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: address, contents })
                }
                // Not part of this protocol.
                Err(_) => continue,
            },
            // ConnectionReset is Windows reporting that an earlier packet found nobody.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset) => Input::Timeout(Instant::now()),
            Err(e) => return Err(e.to_string()),
        };
        rtc.handle_input(input).map_err(|e| e.to_string())?;
    }
}

fn decode(queue: Receiver<Picture>, slot: Weak<Slot>, id: u64, broken: &AtomicBool) {
    let mut decoder = match Decoder::new() {
        Ok(d) => d,
        Err(e) => return tracing::warn!(error = %e, "no H.264 decoder"),
    };
    let mut pixels = Vec::new();
    let mut failed = false;
    for picture in queue {
        // After an error only a keyframe gives a clean picture again.
        if failed && !picture.keyframe {
            continue;
        }
        let yuv = match decoder.decode(&picture.data) {
            Ok(Some(yuv)) => yuv,
            Ok(None) => continue,
            Err(e) => {
                tracing::debug!(error = %e, "camera picture could not be decoded");
                failed = true;
                broken.store(true, Ordering::SeqCst);
                continue;
            }
        };
        failed = false;
        let (width, height) = yuv.dimensions();
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            continue;
        }
        pixels.resize(width * height * 4, 0);
        yuv.write_rgba8(&mut pixels);
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let Some(slot) = slot.upgrade() else { return };
        let look = slot.tune.lock().unwrap().look;
        tune::apply(look, &mut pixels);
        if slot.session.load(Ordering::SeqCst) != id {
            return;
        }
        let mut frame = slot.frame.lock().unwrap();
        std::mem::swap(&mut frame.pixels, &mut pixels);
        (frame.width, frame.height, frame.at) = (width as u32, height as u32, Some(Instant::now()));
        slot.seq.fetch_add(1, Ordering::Release);
    }
}
