//! Mirrors VfrReplayEngine.cs StartAudio/PumpAudio and AudioTrackState (rings stay engine-owned).
use crate::{AacAudioEncoder, EncodedPacket, PcmFormat, Result, StreamSpec};
use std::sync::Mutex;
mod session;
pub use session::AudioSession;
pub const ALL_TRACK_KBPS: i32 = 192;
pub const SOURCE_TRACK_KBPS: i32 = 160;
pub struct TrackPacket {
    pub track_index: usize,
    pub packet: EncodedPacket,
}
#[derive(Clone, Debug)]
pub struct AudioTrackSpec {
    pub name: &'static str,
    pub stream: Option<StreamSpec>,
}
struct Track {
    name: &'static str,
    encoder: Option<AacAudioEncoder>,
}
pub struct AudioTracks {
    tracks: Mutex<Vec<Track>>,
    separate: bool,
}
impl AudioTracks {
    pub fn new(system_format: PcmFormat, separate: bool) -> Result<Self> {
        let tracks = if separate {
            vec![
                Track { name: "All audio", encoder: Some(AacAudioEncoder::new(system_format, ALL_TRACK_KBPS)?) },
                Track { name: "System audio", encoder: Some(AacAudioEncoder::new(system_format, SOURCE_TRACK_KBPS)?) },
                Track { name: "Microphone", encoder: None },
            ]
        } else {
            vec![Track { name: "Audio", encoder: Some(AacAudioEncoder::new(system_format, SOURCE_TRACK_KBPS)?) }]
        };
        Ok(Self { tracks: Mutex::new(tracks), separate })
    }
    fn split_game_discord(&mut self) -> Result<()> {
        let tracks = self.tracks.get_mut().unwrap();
        tracks[1].name = "Game audio";
        tracks.push(Track {
            name: "Discord",
            encoder: Some(AacAudioEncoder::new(PcmFormat::SYSTEM, SOURCE_TRACK_KBPS)?),
        });
        Ok(())
    }
    fn encode_split(&self, mix: &[u8], game: &[u8], discord: &[u8], us: i64) -> Result<Vec<TrackPacket>> {
        let tracks = self.tracks.lock().unwrap();
        let mut out = Vec::new();
        for (i, input) in [(0, mix), (1, game), (3, discord)] {
            append(&mut out, i, tracks[i].encoder.as_ref().unwrap().encode(input, us)?);
        }
        Ok(out)
    }
    pub fn specs(&self) -> Vec<AudioTrackSpec> {
        self.tracks
            .lock()
            .unwrap()
            .iter()
            .map(|t| AudioTrackSpec { name: t.name, stream: t.encoder.as_ref().map(AacAudioEncoder::get_stream_spec) })
            .collect()
    }
    pub fn encode_system(&self, bytes: &[u8], engine_us: i64) -> Result<Vec<TrackPacket>> {
        let tracks = self.tracks.lock().unwrap();
        let mut out = Vec::new();
        for (i, t) in tracks.iter().take(if self.separate { 2 } else { 1 }).enumerate() {
            append(&mut out, i, t.encoder.as_ref().unwrap().encode(bytes, engine_us)?);
        }
        Ok(out)
    }
    pub fn encode_mic(&self, bytes: &[u8], format: PcmFormat, engine_us: i64) -> Result<Vec<TrackPacket>> {
        let mut tracks = self.tracks.lock().unwrap();
        let mut out = Vec::new();
        tracks[0].encoder.as_ref().unwrap().encode_mic(bytes, format)?;
        if self.separate && !bytes.is_empty() {
            if tracks[2].encoder.is_none() {
                tracks[2].encoder = Some(AacAudioEncoder::new(format, SOURCE_TRACK_KBPS)?);
            }
            append(&mut out, 2, tracks[2].encoder.as_ref().unwrap().encode(bytes, engine_us)?);
        }
        Ok(out)
    }
    pub fn pump_silence_to(&self, engine_us: i64) -> Result<Vec<TrackPacket>> {
        let tracks = self.tracks.lock().unwrap();
        let mut out = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            if let Some(e) = &t.encoder {
                append(&mut out, i, e.pump_silence_to(engine_us)?);
            }
        }
        Ok(out)
    }
    pub fn flush(&self) -> Result<Vec<TrackPacket>> {
        let tracks = self.tracks.lock().unwrap();
        let mut out = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            if let Some(e) = &t.encoder {
                append(&mut out, i, e.flush()?);
            }
        }
        Ok(out)
    }
}
fn append(out: &mut Vec<TrackPacket>, index: usize, packets: Vec<EncodedPacket>) {
    out.extend(packets.into_iter().map(|packet| TrackPacket { track_index: index, packet }));
}

#[cfg(test)]
mod split_tests {
    use super::*;
    #[test]
    fn split_does_not_advance_sources_twice() {
        let mut t = AudioTracks::new(PcmFormat::SYSTEM, true).unwrap();
        t.split_game_discord().unwrap();
        assert_eq!(
            t.specs().iter().map(|s| s.name).collect::<Vec<_>>(),
            ["All audio", "Game audio", "Microphone", "Discord"]
        );
        let b = vec![0; 4800 * 8];
        let mut packets = t.encode_split(&b, &b, &b, 0).unwrap();
        packets.extend(t.encode_mic(&b, PcmFormat::SYSTEM, 0).unwrap());
        packets.extend(t.flush().unwrap());
        let times =
            |i: usize| packets.iter().filter(|p| p.track_index == i).map(|p| p.packet.pts_us).collect::<Vec<_>>();
        assert!(!times(0).is_empty());
        for i in 1..4 {
            assert_eq!(times(i), times(0));
        }
    }
}
