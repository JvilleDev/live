#![cfg(windows)]

use live_capture::D3dContext;
use live_core::{EncoderChoice, VideoOutputConfig};
use live_encoder::{EncoderSettings, VideoEncoder};
use live_renderer::Compositor;

fn encode_720p(choice: EncoderChoice) {
    let d3d = D3dContext::new_preferring_nvidia().unwrap();
    let mut compositor = Compositor::new(&d3d.device, &d3d.context).unwrap();
    let config = VideoOutputConfig {
        output_width: 1280,
        output_height: 720,
        fps: 30,
        bitrate_kbps: 3500,
        encoder: choice,
        ..Default::default()
    };
    let mut encoder = VideoEncoder::open(&d3d.device, &EncoderSettings::from(&config)).unwrap();
    println!("{} / {}", d3d.gpu.name, encoder.name());
    let mut packets = Vec::new();
    for pts in 0..10 {
        let slot = encoder.begin_frame().unwrap();
        compositor
            .render(
                encoder.slot_texture(slot),
                [pts as f32 / 10., 0., 0., 1.],
                &[],
            )
            .unwrap();
        packets.extend(encoder.submit(slot, pts, pts == 0).unwrap());
    }
    packets.extend(encoder.flush().unwrap());
    assert_eq!(packets.len(), 10);
    assert!(packets[0].keyframe);
    for (pts, packet) in packets.iter().enumerate() {
        assert_eq!(packet.pts, pts as u64);
        assert!(!packet.data.is_empty());
    }
}

#[test]
#[ignore = "requires a Media Foundation hardware encoder"]
fn hardware_720p() {
    encode_720p(EncoderChoice::Hardware);
}

#[test]
#[ignore = "requires Windows Media Foundation and Direct3D 11"]
fn software_720p() {
    encode_720p(EncoderChoice::Software);
}
