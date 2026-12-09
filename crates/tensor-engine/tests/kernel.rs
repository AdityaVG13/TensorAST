//! Strange Loop: the Quine Seal and the external-signature commit gate.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use tensor_engine::kernel;

#[test]
fn kernel_region_quine_seal_and_external_signature() {
    let source = "engine source";
    let mut region = kernel::ingest(source);
    assert!(region.verify(source));
    assert!(!region.verify("changed"));
    assert_eq!(region.tarski_level, 0);
    region.self_ingest();
    assert_eq!(region.tarski_level, 1);
    assert!(!region.commit(source, &[0; 32]), "zero signature refused");
    let mut signature = [0u8; 32];
    signature[0] = 1;
    assert!(region.commit(source, &signature));
    assert!(!region.commit("changed", &signature));
}
