use super::repair::{complete_rejected_repetition_head, keep_completed_literal};
use crate::control::{Refusal, Work};
use crate::language::{END, ERROR};
use crate::parse::input::Input;
use crate::parse::recovery::facts::STEPS;
use crate::parse::recovery::machine::{Head, Machine, StackId};
use crate::states::PublicState;
use crate::table::Action;
use crate::tree::FLAG_EXTRA;

pub(in crate::parse::recovery) fn prepare_boundary(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: &mut Head,
    work: Work<'_>,
) -> Result<(), Refusal> {
    keep_completed_literal(machine, input, head, work)?;
    complete_rejected_repetition_head(machine, input, head, work)?;
    let Some(look) = head.look else { return Ok(()) };
    let token = look.token;
    let language = machine.language();
    let table = &language.table;
    if head.in_extra()
        || matches!(token.symbol, END | ERROR)
        || token.start >= token.end
        || head.cursor.snapshot != look.after.snapshot
        || !language.lexer.string_token(token.symbol)
        || !table.actions(table.start, END).is_empty()
        || !table.actions(table.start, token.symbol).is_empty()
    {
        return Ok(());
    }
    let mut trial = *head;
    for _ in 0..STEPS {
        work.require(token.start as usize, 1)?;
        let top = machine.arena.stack(trial.stack).value;
        if top.flags & FLAG_EXTRA != 0 || top.contained_err || top.span.0 == top.span.1 {
            break;
        }
        if single_document_body(machine, trial.stack) {
            if table.actions(top.state, token.symbol).is_empty()
                && language.public_states.transition(top.public, token.symbol)
                    == PublicState::INVALID
            {
                *head = trial;
            }
            break;
        }
        let Some(step) = machine.boundary_reduction(top, token)? else {
            break;
        };
        let Some(next) = machine.apply_potential_reduce(trial, step)? else {
            break;
        };
        trial = next;
    }
    Ok(())
}

pub(in crate::parse::recovery) fn single_document_body(
    machine: &Machine<'_>,
    stack: StackId,
) -> bool {
    let node = machine.arena.stack(stack);
    let top = node.value;
    if node.depth_non_extra != 2 || top.flags & FLAG_EXTRA != 0 {
        return false;
    }
    let language = machine.language();
    let table = &language.table;
    let [
        Action::Reduce {
            production,
            child_count: 1,
        },
    ] = table.actions(top.state, END)
    else {
        return false;
    };
    let rule = &language.productions[*production as usize];
    *rule.rhs == [top.symbol]
        && table.actions(table.start, END).is_empty()
        && table.goto(table.start, top.symbol) == Some(top.state)
        && table
            .goto(table.start, rule.lhs)
            .is_some_and(|next| table.actions(next, END) == [Action::Accept])
}
