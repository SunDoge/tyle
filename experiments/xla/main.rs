use prost::Message;
use rxla_pjrt::{Client, Program};
use rxla_xla_proto::xla::{CompileOptionsProto, ExecutableBuildOptionsProto};
use tyle::{Host, extension::Compiler, jit::xla::Xla};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const N: usize = 4096;
    let mut compiler = Compiler::default();
    compiler.register(Xla { lanes: N })?;
    let (script, artifacts) = Host::new().compile_with(&compiler, include_str!("sgd.tyl"))?;
    let kernel = artifacts.get::<Xla>("update").unwrap();
    println!("{}", kernel.stablehlo());
    let path = std::env::var("PJRT_PLUGIN_PATH")?;
    // SAFETY: the host operator supplies a trusted, ABI-compatible PJRT plugin.
    let client = unsafe { Client::load(path) }?;
    // Empty protobuf defaults encode zero replicas, invalid for XLA CPU.
    let options = CompileOptionsProto {
        executable_build_options: Some(ExecutableBuildOptionsProto {
            num_replicas: 1,
            num_partitions: 1,
            device_ordinal: -1,
            ..Default::default()
        }),
        ..Default::default()
    }
    .encode_to_vec();
    let program = client.compile(Program::mlir(kernel.stablehlo().as_bytes()), &options)?;
    let mut workspace = script.workspace()?;
    let mut weights = vec![1.0f32; N];
    let gradient: Vec<_> = (0..N).map(|i| (i as f32 - 2048.) / 1024.).collect();
    for step in 1..=3 {
        kernel
            .check(&[&weights, &gradient], 1_000_000)
            .map_err(|t| format!("{t:?}"))?;
        let w = client.buffer(&[N as i64], &weights)?;
        let g = client.buffer(&[N as i64], &gradient)?;
        let result = program.execute(&[&w, &g])?;
        let updated = result[0].to_vec::<f32>()?;
        assert_eq!(updated.len(), N);
        for i in 0..N {
            let expected = workspace.call::<f32>("update", (weights[i], gradient[i]))?;
            assert_eq!(updated[i], expected);
        }
        weights = updated;
        println!("step {step}: {N} XLA outputs match VM");
    }
    Ok(())
}
