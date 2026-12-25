use openfrog::{decode_wav, encode_wav_with_progress, EncoderConfig, EncodeStatus};

fn main() {
    let input = std::env::args().nth(1).expect("wav path");
    let output = std::env::args().nth(2).expect("ofr path");
    let wav = std::fs::read(&input).unwrap();
    let mut last_pct = -1.0f64;
    let ofr = encode_wav_with_progress(&wav, EncoderConfig::default(), |s: &EncodeStatus| {
        if s.percent - last_pct >= 10.0 || s.percent == 100.0 {
            println!("{:?} {:?} {:.1}% ({}/{})", s.state, s.stage, s.percent, s.processed_points, s.total_points);
            last_pct = s.percent;
        }
    }).unwrap();
    std::fs::write(&output, &ofr).unwrap();
    println!("encoded {} -> {} bytes", wav.len(), ofr.len());
    let dec = decode_wav(&output).unwrap();
    println!("decoded {} bytes, match={}", dec.len(), dec == wav);
    if dec != wav {
        std::fs::write(output.to_string()+".dec.wav", &dec).unwrap();
        let n = dec.iter().zip(wav.iter()).take_while(|(a,b)| a==b).count();
        println!("first diff at {}: {:?} vs {:?}", n, &dec[n.min(dec.len()-1)..], &wav[n.min(wav.len()-1)..n.min(wav.len()-1)+16]);
    }
}
