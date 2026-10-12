//! Async iterator acquisition/steps and the intrinsic Async-from-Sync adapter.
//! All observable calls and awaits execute in verified interpreter frames.
use super::*;
use iterators::IteratorRecord;

#[path = "async_iterator_code.rs"]
mod code;
#[cfg(test)]
#[path = "async_iterator_tests.rs"]
mod tests;

#[derive(Clone, Debug)]
pub(super) struct AsyncFromSyncIterator {
    record: u64,
}
impl AsyncFromSyncIterator {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        pending.push(self.record);
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid async iterator helper state".into())
}
fn id(value: &JsValue) -> Result<u64, JsError> {
    if let JsValue::Object(id) = value {
        Ok(*id)
    } else {
        Err(invalid())
    }
}
impl JsRuntime {
    fn async_iterator_native(&mut self) -> Result<JsValue, JsError> {
        if self.async_iterator_intrinsic == 0 {
            self.async_iterator_intrinsic = id(&self.builtin("[[asyncIterator]]")?)?;
        }
        Ok(JsValue::Object(self.async_iterator_intrinsic))
    }
    pub(super) fn async_iterator_get(
        &mut self,
        value: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper = self.async_iterator_helper("get")?;
        let native = self.async_iterator_native()?;
        if let InvocationResult::Value(value) = self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, native],
            Some(dst),
            false,
            host,
        )? {
            self.put(dst, value)?;
        }
        Ok(())
    }
    pub(super) fn async_iterator_step(
        &mut self,
        record: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.record(&record)?;
        let helper = self.async_iterator_helper("step")?;
        let native = self.async_iterator_native()?;
        if let InvocationResult::Value(value) = self.invoke(
            helper,
            JsValue::Undefined,
            vec![record, native],
            Some(dst),
            false,
            host,
        )? {
            self.put(dst, value)?;
        }
        Ok(())
    }
    pub(super) fn async_iterator_close(
        &mut self,
        record: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.record(&record)?;
        let Some(Handler {
            kind: HandlerKind::ActiveFinally(completion),
            ..
        }) = self.frames.last().and_then(|frame| frame.handlers.last())
        else {
            return Err(JsError::Verification(
                "AsyncIteratorClose requires an active finally completion".into(),
            )
            .into());
        };
        let throwing = matches!(completion, Completion::Throw { .. });
        let helper = self.async_iterator_helper("close")?;
        let native = self.async_iterator_native()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![record, JsValue::Boolean(throwing), native],
            None,
            false,
            host,
        )?;
        Ok(())
    }
    fn async_record_read(&mut self, record: &JsValue, slot: u8) -> ResultValue {
        let state = self.record(record)?;
        let value = match slot {
            0 => return Ok(JsValue::Boolean(state.done)),
            1 => &state.iterator,
            2 => &state.next,
            _ => return Err(invalid().into()),
        };
        let bytes = value_bytes(value);
        let work = if let JsValue::HostFunction(name) = value {
            name.len() as u64 + 1
        } else {
            1
        };
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        let state = self.record(record)?;
        Ok(if slot == 1 {
            state.iterator.clone()
        } else {
            state.next.clone()
        })
    }
    pub(super) fn call_async_iterator_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[asyncIterator.self]]" {
            return Ok(InvocationResult::Value(this));
        }
        if name != "[[asyncIterator]]" {
            let operation = match name {
                "AsyncFromSyncIterator.prototype.next" => "next",
                "AsyncFromSyncIterator.prototype.return" => "return",
                "AsyncFromSyncIterator.prototype.throw" => "throw",
                _ => return Err(invalid().into()),
            };
            let present = !args.is_empty();
            let value = args.into_iter().next().unwrap_or(JsValue::Undefined);
            let helper = self.async_iterator_helper(operation)?;
            let native = self.async_iterator_native()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![this, value, JsValue::Boolean(present), native],
                destination,
                false,
                host,
            );
        }
        let mut args = args.into_iter();
        let operation = args.next().unwrap_or(JsValue::Undefined);
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let c = args.next().unwrap_or(JsValue::Undefined);
        self.charge(1)?;
        let result = match operation {
            JsValue::Number(0.0) => {
                if !is_object(&a) {
                    return Err(JsException::type_error("iterator result is not an object").into());
                }
                a
            }
            JsValue::Number(1.0) => {
                if matches!(a, JsValue::Null | JsValue::Undefined) {
                    JsValue::Undefined
                } else if self.is_callable(&a) {
                    a
                } else {
                    return Err(JsException::type_error("iterator method is not callable").into());
                }
            }
            JsValue::Number(2.0) => {
                if !is_object(&a) {
                    return Err(JsException::type_error("iterator is not an object").into());
                }
                self.object(
                    ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                        iterator: a,
                        next: b,
                        current: JsValue::Undefined,
                        done: false,
                        has_value: false,
                    })),
                    None,
                )?
            }
            JsValue::Number(3.0) => {
                self.record(&a)?;
                self.object(
                    ObjectKind::AsyncFromSyncIterator(Box::new(AsyncFromSyncIterator {
                        record: id(&a)?,
                    })),
                    Some(self.async_from_sync_iterator_prototype),
                )?
            }
            JsValue::Number(4.0) => {
                let record = if let JsValue::Object(id) = a {
                    match &self.get_object(id)?.kind {
                        ObjectKind::AsyncFromSyncIterator(adapter) => Some(adapter.record),
                        _ => None,
                    }
                } else {
                    None
                };
                JsValue::Object(record.ok_or_else(|| {
                    JsException::type_error("incompatible Async-from-Sync Iterator receiver")
                })?)
            }
            JsValue::Number(5.0) => {
                let slot = match b {
                    JsValue::Number(0.0) => 0,
                    JsValue::Number(1.0) => 1,
                    JsValue::Number(2.0) => 2,
                    _ => return Err(invalid().into()),
                };
                self.async_record_read(&a, slot)?
            }
            JsValue::Number(6.0) => self.store_iterator_value(&a, b.is_truthy(), c)?,
            JsValue::Number(7.0) => self.iterator_result(a, b.is_truthy())?,
            JsValue::Number(8.0) => {
                // IteratorClose is allowed to consume this private snapshot,
                // never the adapter's reusable cached sync iterator record.
                let iterator = self.async_record_read(&a, 1)?;
                self.object(
                    ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                        iterator,
                        next: JsValue::Undefined,
                        current: JsValue::Undefined,
                        done: false,
                        has_value: false,
                    })),
                    None,
                )?
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }
}
