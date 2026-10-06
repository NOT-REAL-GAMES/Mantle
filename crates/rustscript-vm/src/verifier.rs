use crate::bytecode::*;
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationError {
    pub span: Span,
    pub message: String,
}
impl std::fmt::Display for VerificationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} at {}..{}",
            self.message, self.span.start, self.span.end
        )
    }
}
impl std::error::Error for VerificationError {}

fn error(span: Span, message: impl Into<String>) -> VerificationError {
    VerificationError {
        span,
        message: message.into(),
    }
}

struct Flow {
    reads: Vec<usize>,
    write: Option<usize>,
    next: Vec<usize>,
}

fn check_type(ty: &Type) -> Result<(), VerificationError> {
    let mut pending = vec![(ty, 0)];
    let mut count = 0;
    while let Some((ty, depth)) = pending.pop() {
        count += 1;
        if depth > 128 || count > 100_000 {
            return Err(error(Span::default(), "type complexity limit exceeded"));
        }
        match ty {
            Type::Array(inner) | Type::Task(inner) => pending.push((inner, depth + 1)),
            Type::Record(fields) => {
                let mut previous: Option<&str> = None;
                for (name, inner) in fields {
                    if previous.is_some_and(|p| p >= name.as_str()) {
                        return Err(error(
                            Span::default(),
                            "record fields must be unique and sorted",
                        ));
                    }
                    previous = Some(name);
                    pending.push((inner, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Verify all instruction shapes, then definite initialization along reachable paths.
pub fn verify(program: &Program) -> Result<(), VerificationError> {
    if program.functions.len() > 10_000 || program.hosts.len() > 10_000 {
        return Err(error(Span::default(), "program complexity limit exceeded"));
    }
    let entry = program
        .functions
        .get(program.entry)
        .ok_or_else(|| error(Span::default(), "invalid entry function"))?;
    if entry.params != 0 || entry.result != Type::Void {
        return Err(error(
            Span::default(),
            "entry must have zero parameters and return void",
        ));
    }
    for function in &program.functions {
        check_type(&function.result)?;
        if function.registers.len() > 100_000
            || function.code.len() > 100_000
            || function.params > function.registers.len()
        {
            return Err(error(
                Span::default(),
                "function complexity or parameter limit exceeded",
            ));
        }
        for ty in &function.registers {
            check_type(ty)?;
        }
    }
    for host in &program.hosts {
        check_type(&host.result)?;
        for ty in &host.params {
            check_type(ty)?;
        }
        if host.params.len() > 1000 || !host.params.iter().chain([&host.result]).all(host_type) {
            return Err(error(
                Span::default(),
                "host signatures support only scalar values and closed records",
            ));
        }
    }
    for function in &program.functions {
        verify_function(program, function)?;
    }
    Ok(())
}

pub(crate) fn host_type(ty: &Type) -> bool {
    match ty {
        Type::Number | Type::Boolean | Type::String | Type::Void => true,
        Type::Record(fields) => fields.iter().all(|(_, ty)| host_type(ty)),
        _ => false,
    }
}

fn verify_function(program: &Program, function: &Function) -> Result<(), VerificationError> {
    if function.code.is_empty() {
        return Err(error(Span::default(), "function has no instructions"));
    }
    // Bound analysis memory independently of runtime quotas. A malicious bytecode
    // program must not request a registers × instructions allocation without a cap.
    if function.registers.len().saturating_mul(function.code.len()) > 8_000_000 {
        return Err(error(Span::default(), "verification state limit exceeded"));
    }
    let mut flows = Vec::with_capacity(function.code.len());
    for (pc, instruction) in function.code.iter().enumerate() {
        let span = instruction.span;
        let reg = |index: usize| {
            function
                .registers
                .get(index)
                .ok_or_else(|| error(span, "register out of bounds"))
        };
        let expect = |index, ty: &Type| -> Result<(), VerificationError> {
            if reg(index)? == ty {
                Ok(())
            } else {
                Err(error(span, "register type mismatch"))
            }
        };
        let mut flow = Flow {
            reads: Vec::new(),
            write: None,
            next: vec![pc + 1],
        };
        match &instruction.op {
            Op::Constant { dst, value } => {
                let ty = match value {
                    Constant::Number(_) => Type::Number,
                    Constant::Boolean(_) => Type::Boolean,
                    Constant::String(_) => Type::String,
                    Constant::Void => Type::Void,
                };
                expect(*dst, &ty)?;
                flow.write = Some(*dst);
            }
            Op::Move { dst, src } => {
                expect(*dst, reg(*src)?)?;
                flow.reads.push(*src);
                flow.write = Some(*dst);
            }
            Op::Binary {
                dst,
                op,
                left,
                right,
            } => {
                expect(*right, reg(*left)?)?;
                match op {
                    Binary::Eq | Binary::Ne => {
                        if !matches!(reg(*left)?, Type::Number | Type::Boolean | Type::String) {
                            return Err(error(span, "equality requires scalar operands"));
                        }
                        expect(*dst, &Type::Boolean)?;
                    }
                    Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge => {
                        expect(*left, &Type::Number)?;
                        expect(*dst, &Type::Boolean)?;
                    }
                    _ => {
                        expect(*left, &Type::Number)?;
                        expect(*dst, &Type::Number)?;
                    }
                }
                flow.reads.extend([*left, *right]);
                flow.write = Some(*dst);
            }
            Op::Unary { dst, op, src } => {
                let ty = match op {
                    Unary::Neg => Type::Number,
                    Unary::Not => Type::Boolean,
                };
                expect(*src, &ty)?;
                expect(*dst, &ty)?;
                flow.reads.push(*src);
                flow.write = Some(*dst);
            }
            Op::Jump { target } => flow.next = vec![*target],
            Op::JumpIfFalse { condition, target } => {
                expect(*condition, &Type::Boolean)?;
                flow.reads.push(*condition);
                flow.next.push(*target);
            }
            Op::Call {
                dst,
                function: callee,
                args,
            } => {
                let callee = program
                    .functions
                    .get(*callee)
                    .ok_or_else(|| error(span, "function out of bounds"))?;
                if args.len() != callee.params {
                    return Err(error(span, "call argument count mismatch"));
                }
                for (arg, ty) in args.iter().zip(&callee.registers) {
                    expect(*arg, ty)?;
                }
                let result = if callee.is_async {
                    Type::Task(Box::new(callee.result.clone()))
                } else {
                    callee.result.clone()
                };
                expect(*dst, &result)?;
                flow.reads.extend(args);
                flow.write = Some(*dst);
            }
            Op::HostCall { dst, host, args } => {
                let host = program
                    .hosts
                    .get(*host)
                    .ok_or_else(|| error(span, "host function out of bounds"))?;
                if args.len() != host.params.len() {
                    return Err(error(span, "host argument count mismatch"));
                }
                for (arg, ty) in args.iter().zip(&host.params) {
                    expect(*arg, ty)?;
                }
                let result = if host.is_async {
                    Type::Task(Box::new(host.result.clone()))
                } else {
                    host.result.clone()
                };
                expect(*dst, &result)?;
                flow.reads.extend(args);
                flow.write = Some(*dst);
            }
            Op::Return { src } => {
                expect(*src, &function.result)?;
                flow.reads.push(*src);
                flow.next.clear();
            }
            Op::Array { dst, items } => {
                let Type::Array(inner) = reg(*dst)? else {
                    return Err(error(span, "array destination type mismatch"));
                };
                for item in items {
                    expect(*item, inner)?;
                }
                flow.reads.extend(items);
                flow.write = Some(*dst);
            }
            Op::Record { dst, fields } => {
                let Type::Record(types) = reg(*dst)? else {
                    return Err(error(span, "record destination type mismatch"));
                };
                if fields.len() != types.len() {
                    return Err(error(span, "record field count mismatch"));
                }
                for (field, (_, ty)) in fields.iter().zip(types) {
                    expect(*field, ty)?;
                }
                flow.reads.extend(fields);
                flow.write = Some(*dst);
            }
            Op::GetIndex { dst, array, index }
            | Op::SetIndex {
                array,
                index,
                src: dst,
            } => {
                let Type::Array(inner) = reg(*array)? else {
                    return Err(error(span, "index receiver must be an array"));
                };
                expect(*index, &Type::Number)?;
                expect(*dst, inner)?;
                flow.reads.extend([*array, *index]);
                if matches!(instruction.op, Op::GetIndex { .. }) {
                    flow.write = Some(*dst);
                } else {
                    flow.reads.push(*dst);
                }
            }
            Op::GetField { dst, object, field }
            | Op::SetField {
                object,
                field,
                src: dst,
            } => {
                let Type::Record(fields) = reg(*object)? else {
                    return Err(error(span, "field receiver must be a record"));
                };
                let (_, ty) = fields
                    .get(*field)
                    .ok_or_else(|| error(span, "field out of bounds"))?;
                expect(*dst, ty)?;
                flow.reads.push(*object);
                if matches!(instruction.op, Op::GetField { .. }) {
                    flow.write = Some(*dst);
                } else {
                    flow.reads.push(*dst);
                }
            }
            Op::Length { dst, array } => {
                if !matches!(reg(*array)?, Type::Array(_)) {
                    return Err(error(span, "length receiver must be an array"));
                }
                expect(*dst, &Type::Number)?;
                flow.reads.push(*array);
                flow.write = Some(*dst);
            }
            Op::Await { dst, task } => {
                if !function.is_async {
                    return Err(error(span, "await requires an async function"));
                }
                let Type::Task(inner) = reg(*task)? else {
                    return Err(error(span, "await requires a task"));
                };
                expect(*dst, inner)?;
                flow.reads.push(*task);
                flow.write = Some(*dst);
            }
        }
        for &target in &flow.next {
            if target >= function.code.len() {
                return Err(error(span, "branch or fallthrough leaves the function"));
            }
        }
        flows.push(flow);
    }
    let mut states: Vec<Option<Vec<bool>>> = vec![None; function.code.len()];
    let mut initial = vec![false; function.registers.len()];
    initial[..function.params].fill(true);
    states[0] = Some(initial);
    let mut queue = VecDeque::from([0]);
    let mut work = 0usize;
    while let Some(pc) = queue.pop_front() {
        work = work.saturating_add(
            function
                .registers
                .len()
                .max(1)
                .saturating_mul(flows[pc].next.len() + 1),
        );
        if work > 32_000_000 {
            return Err(error(
                function.code[pc].span,
                "verification work limit exceeded",
            ));
        }
        let mut state = states[pc].as_ref().expect("queued states exist").clone();
        if let Some(dst) = flows[pc].write {
            state[dst] = true;
        }
        for &next in &flows[pc].next {
            let changed = if let Some(old) = &mut states[next] {
                let mut changed = false;
                for (old, &new) in old.iter_mut().zip(&state) {
                    if *old && !new {
                        *old = false;
                        changed = true;
                    }
                }
                changed
            } else {
                states[next] = Some(state.clone());
                true
            };
            if changed {
                queue.push_back(next);
            }
        }
    }
    for (pc, state) in states.iter().enumerate() {
        if let Some(state) = state
            && flows[pc].reads.iter().any(|&reg| !state[reg])
        {
            return Err(error(
                function.code[pc].span,
                "register may be uninitialized",
            ));
        }
    }
    Ok(())
}
