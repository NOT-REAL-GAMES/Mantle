//! Lowering for the `with` statement (ECMA-262 14.11) and for identifier
//! references that are lexically inside one.
//!
//! The VM keeps a `with` binding object in an ordinary environment that
//! declarative lookups pass through. Everything observable about an object
//! Environment Record (HasProperty, the @@unscopables check, Get and Set) is
//! emitted here as ordinary instructions, so Proxy traps, accessors and their
//! yields behave exactly as they do for a property access written by hand.
//! Code outside a `with` statement is lowered exactly as before.
use super::*;
use oxc_ast_visit::Visit;
use rustscript_vm::js::JsWellKnownSymbol;

/// True when the expression contains a call written as `eval(...)`. Calls
/// inside nested functions are counted too; the answer only selects the more
/// careful of two correct lowerings.
pub(super) fn calls_direct_eval(expression: &Expression<'_>) -> bool {
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
            if matches!(call.callee.get_inner_expression(), Expression::Identifier(id) if id.name.as_str() == "eval")
            {
                self.0 = true;
            } else {
                oxc_ast_visit::walk::walk_call_expression(self, call);
            }
        }
    }
    let mut finder = Finder(false);
    finder.visit_expression(expression);
    finder.0
}

/// Per-function temporaries of the resolution sequence. Each one is dead once
/// the sequence that wrote it has finished, so one set serves every reference.
#[derive(Clone, Copy)]
pub(super) struct WithScratch {
    undefined: u16,
    one: u16,
    depth: u16,
    test: u16,
    symbol: u16,
    unscopables: u16,
}

impl Compiler<'_> {
    fn with_scratch(&mut self, f: &mut FunctionBuilder, span: Span) -> R<WithScratch> {
        if let Some(scratch) = f.with_scratch {
            return Ok(scratch);
        }
        let scratch = WithScratch {
            undefined: self.reg(f, span)?,
            one: self.reg(f, span)?,
            depth: self.reg(f, span)?,
            test: self.reg(f, span)?,
            symbol: self.reg(f, span)?,
            unscopables: self.reg(f, span)?,
        };
        f.with_scratch = Some(scratch);
        Ok(scratch)
    }

    /// The place an identifier refers to. Inside a `with` statement this runs
    /// ResolveBinding now: each enclosing binding object is asked HasProperty
    /// and then consulted for @@unscopables, nearest first, until one accepts
    /// the name or a declarative binding comes first.
    pub(super) fn name_place(
        &mut self,
        f: &mut FunctionBuilder,
        name: &str,
        span: Span,
    ) -> R<Place> {
        if self.with_depth == 0 {
            return Ok(Place::Name(name.to_owned()));
        }
        let scratch = self.with_scratch(f, span)?;
        let key = self.text(f, name, span)?;
        let base = self.reg(f, span)?;
        for (dst, value) in [
            (scratch.undefined, C::Undefined),
            (scratch.one, C::Number(1.0)),
            (scratch.depth, C::Number(0.0)),
        ] {
            self.emit(f, I::Constant { dst, value }, span)?;
        }
        let start = f.function.code.len();
        self.emit(
            f,
            I::WithObject {
                dst: base,
                depth: scratch.depth,
                name: name.to_owned(),
            },
            span,
        )?;
        let mut exits = vec![self.with_found(f, scratch, base, span)?];
        self.emit(
            f,
            I::Binary {
                dst: scratch.test,
                op: B::In,
                left: key,
                right: base,
            },
            span,
        )?;
        let next = self.with_unless(f, scratch.test, span)?;
        self.emit(
            f,
            I::WellKnownSymbol {
                dst: scratch.symbol,
                symbol: JsWellKnownSymbol::Unscopables,
            },
            span,
        )?;
        self.emit(
            f,
            I::GetProperty {
                dst: scratch.unscopables,
                object: base,
                key: scratch.symbol,
            },
            span,
        )?;
        self.emit(
            f,
            I::Unary {
                dst: scratch.test,
                op: U::IsObject,
                value: scratch.unscopables,
            },
            span,
        )?;
        exits.push(self.with_unless(f, scratch.test, span)?);
        self.emit(
            f,
            I::GetProperty {
                dst: scratch.test,
                object: scratch.unscopables,
                key,
            },
            span,
        )?;
        exits.push(self.with_unless(f, scratch.test, span)?);
        Self::patch(f, next, f.function.code.len());
        self.emit(
            f,
            I::Binary {
                dst: scratch.depth,
                op: B::Add,
                left: scratch.depth,
                right: scratch.one,
            },
            span,
        )?;
        self.emit(f, I::Jump { target: start }, span)?;
        for exit in exits {
            Self::patch(f, exit, f.function.code.len());
        }
        Ok(Place::With {
            base,
            key,
            name: name.to_owned(),
        })
    }

    fn with_unless(&mut self, f: &mut FunctionBuilder, condition: u16, span: Span) -> R<usize> {
        self.emit(
            f,
            I::JumpIfFalse {
                condition,
                target: 0,
            },
            span,
        )
    }

    /// Branches away when `base` holds no binding object.
    fn with_found(
        &mut self,
        f: &mut FunctionBuilder,
        scratch: WithScratch,
        base: u16,
        span: Span,
    ) -> R<usize> {
        self.emit(
            f,
            I::Binary {
                dst: scratch.test,
                op: B::StrictNotEqual,
                left: base,
                right: scratch.undefined,
            },
            span,
        )?;
        self.with_unless(f, scratch.test, span)
    }

    /// GetValue of a resolved identifier; `type_of` applies the operator that
    /// tolerates an unresolvable reference.
    pub(super) fn with_load(
        &mut self,
        f: &mut FunctionBuilder,
        (base, key, name): (u16, u16, &str),
        type_of: bool,
        span: Span,
    ) -> R<u16> {
        let scratch = self.with_scratch(f, span)?;
        let dst = self.reg(f, span)?;
        let plain = self.with_found(f, scratch, base, span)?;
        // Object Environment Record GetBindingValue: HasProperty, then Get.
        self.emit(
            f,
            I::Binary {
                dst: scratch.test,
                op: B::In,
                left: key,
                right: base,
            },
            span,
        )?;
        let missing = self.with_unless(f, scratch.test, span)?;
        self.emit(
            f,
            I::GetProperty {
                dst,
                object: base,
                key,
            },
            span,
        )?;
        let present = self.emit(f, I::Jump { target: 0 }, span)?;
        Self::patch(f, missing, f.function.code.len());
        if f.function.strict {
            self.emit(
                f,
                I::ThrowReferenceError {
                    message: format!("{name} is not defined"),
                },
                span,
            )?;
        }
        self.emit(
            f,
            I::Constant {
                dst,
                value: C::Undefined,
            },
            span,
        )?;
        Self::patch(f, present, f.function.code.len());
        if type_of {
            self.emit(
                f,
                I::Unary {
                    dst,
                    op: U::TypeOf,
                    value: dst,
                },
                span,
            )?;
        }
        let done = self.emit(f, I::Jump { target: 0 }, span)?;
        Self::patch(f, plain, f.function.code.len());
        let name = name.to_owned();
        self.emit(
            f,
            if type_of {
                I::TypeOfName { dst, name }
            } else {
                I::GetName { dst, name }
            },
            span,
        )?;
        Self::patch(f, done, f.function.code.len());
        Ok(dst)
    }

    /// PutValue on a resolved identifier.
    pub(super) fn with_store(
        &mut self,
        f: &mut FunctionBuilder,
        (base, key, name): (u16, u16, String),
        value: u16,
        span: Span,
    ) -> R<()> {
        let scratch = self.with_scratch(f, span)?;
        let plain = self.with_found(f, scratch, base, span)?;
        // Object Environment Record SetMutableBinding: HasProperty, then Set.
        self.emit(
            f,
            I::Binary {
                dst: scratch.test,
                op: B::In,
                left: key,
                right: base,
            },
            span,
        )?;
        let missing = if f.function.strict {
            Some(self.with_unless(f, scratch.test, span)?)
        } else {
            None
        };
        self.emit(
            f,
            I::SetProperty {
                object: base,
                key,
                value,
            },
            span,
        )?;
        let done = self.emit(f, I::Jump { target: 0 }, span)?;
        if let Some(missing) = missing {
            Self::patch(f, missing, f.function.code.len());
            self.emit(
                f,
                I::ThrowReferenceError {
                    message: format!("{name} is not defined"),
                },
                span,
            )?;
        }
        Self::patch(f, plain, f.function.code.len());
        self.emit(f, I::SetName { name, src: value }, span)?;
        Self::patch(f, done, f.function.code.len());
        Ok(())
    }

    /// `delete identifier` inside a `with` statement.
    pub(super) fn with_delete(
        &mut self,
        f: &mut FunctionBuilder,
        name: &str,
        span: Span,
    ) -> R<u16> {
        let Place::With { base, key, name } = self.name_place(f, name, span)? else {
            unreachable!("identifier inside a with statement")
        };
        let scratch = self.with_scratch(f, span)?;
        let dst = self.reg(f, span)?;
        let plain = self.with_found(f, scratch, base, span)?;
        self.emit(
            f,
            I::DeleteProperty {
                dst,
                object: base,
                key,
            },
            span,
        )?;
        let done = self.emit(f, I::Jump { target: 0 }, span)?;
        Self::patch(f, plain, f.function.code.len());
        self.emit(f, I::DeleteName { dst, name }, span)?;
        Self::patch(f, done, f.function.code.len());
        Ok(dst)
    }

    /// A captured Reference for a destructuring target, resolved now.
    pub(super) fn with_reference(
        &mut self,
        f: &mut FunctionBuilder,
        name: &str,
        span: Span,
    ) -> R<u16> {
        let Place::With { base, name, .. } = self.name_place(f, name, span)? else {
            unreachable!("identifier inside a with statement")
        };
        let dst = self.reg(f, span)?;
        self.emit(f, I::WithReference { dst, base, name }, span)?;
        Ok(dst)
    }

    pub(super) fn with_statement(
        &mut self,
        f: &mut FunctionBuilder,
        statement: &WithStatement<'_>,
        labels: &[&str],
    ) -> R<()> {
        let span = statement.span;
        let object = self.expr(f, &statement.object)?;
        if f.scopes >= 256 {
            return Err(self.err(span, "lexical scope depth exceeded"));
        }
        // A labelled break leaves through the scope depth recorded here, so
        // the control record is opened before the environment is entered.
        if !labels.is_empty() {
            Self::control(f, labels, false, false);
        }
        self.emit(f, I::EnterWith { object }, span)?;
        f.scopes += 1;
        self.with_depth += 1;
        let body = self.statement(f, &statement.body, &[]);
        self.with_depth -= 1;
        body?;
        self.emit(f, I::ExitScope, span)?;
        f.scopes -= 1;
        if !labels.is_empty() {
            Self::finish_control(f, 0);
        }
        Ok(())
    }
}
