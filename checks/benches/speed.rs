//! How long the busy paths take. `cargo bench` says how each did against the last run on this computer.
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use std::hint::black_box;
use xtermium_checks::{picture, rdp_proto, telnet, vault};

/// A 1920 x 1080 desktop's pixels, no two rows alike.
fn screen() -> Vec<u8> {
    (0..1920 * 1080 * 4u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8 | u8::from(i % 4 == 3)).collect()
}

fn speed(c: &mut Criterion) {
    let px = screen();
    let frame = [&[0, 0, 0, 0][..], &1920u16.to_le_bytes(), &1080u16.to_le_bytes(), &px].concat();
    let mut g = c.benchmark_group("desktop");
    g.throughput(Throughput::Bytes(frame.len() as u64));
    let mut shown = picture::Picture::new(1920, 1080);
    g.bench_function("paint a full frame", |b| b.iter(|| shown.paint(black_box(&frame))));
    let mut wire = vec![];
    rdp_proto::FromHelper::Frame(frame.clone()).write(&mut wire).unwrap();
    g.bench_function("read a full frame from the helper", |b| {
        b.iter(|| rdp_proto::FromHelper::read(&mut black_box(&wire[..])).unwrap())
    });
    let dib = picture::to_dib(1920, 1080, &px);
    g.bench_function("screenshot to the clipboard", |b| b.iter(|| picture::to_dib(1920, 1080, black_box(&px))));
    g.bench_function("screenshot from the clipboard", |b| b.iter(|| picture::from_dib(black_box(&dib)).unwrap()));
    g.finish();

    let text = "drwxr-xr-x  2 sotiris sotiris 4096 \x1b[1;34mprojects\x1b[0m\r\n".repeat(16 << 10).into_bytes();
    let mut g = c.benchmark_group("terminal");
    g.throughput(Throughput::Bytes(text.len() as u64));
    let (mut t, mut out, mut reply) = (telnet::Telnet::new("xterm", (80, 24)), vec![], vec![]);
    g.bench_function("telnet output", |b| {
        b.iter(|| {
            out.clear();
            t.input(black_box(&text), &mut out, &mut reply);
        })
    });
    g.bench_function("seal a file", |b| b.iter(|| vault::seal(&[7; 32], "sessions", black_box(&text))));
    g.finish();
}

criterion_group! {
    name = benches;
    // A tenth slower or faster is this computer's own noise.
    config = Criterion::default().noise_threshold(0.1).sample_size(30);
    targets = speed
}
criterion_main!(benches);
