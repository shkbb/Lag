//! Shared by the tests: a tone and a decoder to hear it with.
use lag_ffi::ffmpeg as ff;

pub fn decode(packets: &[lag_audio::EncodedPacket], extra: &[u8]) -> Vec<f32> {
    unsafe {
        let codec = ff::avcodec_find_decoder(ff::AV_CODEC_ID_AAC);
        assert!(!codec.is_null());
        let mut ctx = ff::avcodec_alloc_context3(codec);
        let mut frame = ff::av_frame_alloc();
        let mut pkt = ff::av_packet_alloc();
        (*ctx).extradata = ff::av_mallocz(extra.len() + 64).cast();
        (*ctx).extradata_size = extra.len() as i32;
        std::ptr::copy_nonoverlapping(extra.as_ptr(), (*ctx).extradata, extra.len());
        assert_eq!(ff::avcodec_open2(ctx, codec, std::ptr::null_mut()), 0);
        let mut samples = Vec::new();
        for p in packets {
            assert_eq!(ff::av_new_packet(pkt, p.data.len() as i32), 0);
            std::ptr::copy_nonoverlapping(p.data.as_ptr(), (*pkt).data, p.data.len());
            assert_eq!(ff::avcodec_send_packet(ctx, pkt), 0);
            ff::av_packet_unref(pkt);
            while ff::avcodec_receive_frame(ctx, frame) >= 0 {
                assert_eq!((*frame).format, ff::AV_SAMPLE_FMT_FLTP);
                samples.extend_from_slice(std::slice::from_raw_parts(
                    (*frame).data[0].cast::<f32>(),
                    (*frame).nb_samples as usize,
                ));
                ff::av_frame_unref(frame);
            }
        }
        ff::av_packet_free(&mut pkt);
        ff::av_frame_free(&mut frame);
        ff::avcodec_free_context(&mut ctx);
        samples
    }
}
