use tems_mp3::sbr::encoder_tables::{
    block_quantize, compress_magnitude, log2_approx, quantization_floor,
    quantize_band_coefficients, sqrt_approx,
};

#[test]
fn thomson_0479xxx_helpers_behave_as_reference() {
    for &(x, expect) in &[(1.0f32, 0.0f64), (2.0, 1.0), (4.0, 2.0), (8.0, 3.0)] {
        let got = log2_approx(x);
        assert!((got - expect).abs() < 0.02, "log2_approx({x}) = {got}");
    }
    for &(x, expect) in &[(1.0f32, 1.0f32), (4.0, 2.0), (16.0, 4.0), (2.0, 1.41421356)] {
        let got = sqrt_approx(x);
        assert!(
            (got - expect).abs() < expect * 0.015,
            "sqrt_approx({x}) = {got}, expected {expect}"
        );
    }
    assert!((compress_magnitude(16.0) - 8.0).abs() < 1e-4);
    assert!(quantization_floor(1.0, 2.0, 1.0, 0.0).is_nan());
    let qf = quantization_floor(100.0, 1.0, 1.0, 0.0);
    assert!(qf.is_finite() && qf <= 0.0);

    let target = [1.0f32, 2.0, 3.0, 4.0];
    let input = [1.0f32, 2.0, 3.0, 4.0];
    let mut q = [0i32; 4];
    let err = block_quantize(&target, &input, &mut q, 0);
    assert!(err.is_finite());
    assert!(q.iter().all(|&v| v >= 0));

    let coeffs = [0.25f32, -0.5, 1.0, -2.0];
    let edges = [0usize, 2, 4];
    let codes = [0, 4];
    let mut out = [0i32; 4];
    quantize_band_coefficients(
        2,
        &edges,
        &coeffs,
        &codes,
        2,
        false,
        0,
        &[0, 0, 0],
        0,
        &mut out,
    );
    assert!(out.iter().any(|&v| v != 0));
}

#[test]
fn allocation_orchestration_uses_thomson_tables() {
    use tems_mp3::sbr::alloc::{
        allocate_blocks, channel_weights, quantize_block_to_distortion, target_distortion,
    };

    let blocks = vec![
        vec![10.0f32, 25.0, 4.0, 0.5, 12.0, 0.0],
        vec![1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0],
        vec![100.0f32, 50.0, 20.0, 10.0],
    ];
    let low = allocate_blocks(&blocks, 60);
    let high = allocate_blocks(&blocks, 600);
    assert_eq!(low.len(), blocks.len());
    assert_eq!(high.len(), blocks.len());
    let low_bits: usize = low.iter().map(|r| r.bits).sum();
    let high_bits: usize = high.iter().map(|r| r.bits).sum();
    assert!(high_bits >= low_bits);
    for r in low.iter().chain(high.iter()) {
        assert!(r.distortion.is_finite());
        assert!(r.reconstructed_energy.is_finite());
    }

    let q = quantize_block_to_distortion(&blocks[0], 1e9, 0.0);
    assert!(q.distortion.is_finite());
    assert_eq!(q.q.len(), blocks[0].len());

    let weights = channel_weights(&[3.0, 1.0]);
    assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    assert!(weights[0] > weights[1]);
    assert_eq!(channel_weights(&[0.0, 0.0]), vec![0.15, 0.15]);

    let td = target_distortion(10.0, 100.0, false, 1000.0);
    let td_st = target_distortion(10.0, 100.0, true, 1000.0);
    assert!(td > 0.0);
    assert!(td_st > td);
    assert!(target_distortion(10.0, 100.0, true, 1.0) <= 1.0621);
}
