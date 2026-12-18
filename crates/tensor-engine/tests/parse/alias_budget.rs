//! Alias lookahead while publishing a tree charges Publish fuel.
#![allow(clippy::unwrap_used)]
use super::*;

#[test]
fn alias_lookahead_stops_when_publish_fuel_runs_out() {
    let l = crate::compile_grammar_json(r#"{"name":"probe","rules":{"source":{"type":"PATTERN","value":"[a-z]+"}}}"#,None).unwrap();
    let mut b = Builder::new(2);
    let ids = [b.leaf(1,0,1,true), b.leaf(1,1,2,true)];
    let root = b.branch_with_control(1,0,2,ids.into_iter().map(|node| Edge {node,info:ChildInfo::default()}),None).unwrap();
    let mut s = PublishState::new(&b,root,2);
    let job = s.jobs.pop().unwrap();
    assert!(s.run_job(&b,&l,job,Some(&crate::control::Invocation::new(1))).is_none());
    assert!(s.walk[0].structural <= 1);
}
