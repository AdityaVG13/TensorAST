//! Crucible: a bounded abstract interpreter. It runs only inside a call, fuel
//! is mandatory, and the trace is its only output. Effect intents reduce to
//! token cost; nothing runs in the background.

/// One trace step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Instruction text.
    pub node: Box<str>,
    /// Evidence grade of the step.
    pub grade: u8,
    /// Token cost this step spent.
    pub cost: u64,
}

/// One bounded interpretation trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    /// Steps taken, in order.
    pub steps: Vec<Step>,
    /// Fuel actually spent.
    pub fuel_used: u64,
    /// Whether fuel ran out before every instruction ran.
    pub truncated: bool,
}

/// Interpret `instructions` within `fuel`. Every step costs its own byte length
/// as tokens; the trace never exceeds the declared fuel.
#[must_use]
pub fn interpret(instructions: &[&str], fuel: u64) -> Trace {
    let mut steps = Vec::new();
    let mut used = 0;
    let mut truncated = false;
    for instruction in instructions {
        let cost = instruction.len() as u64;
        if used + cost > fuel {
            truncated = true;
            break;
        }
        used += cost;
        steps.push(Step {
            node: (*instruction).into(),
            grade: 2,
            cost,
        });
    }
    Trace {
        steps,
        fuel_used: used,
        truncated,
    }
}
