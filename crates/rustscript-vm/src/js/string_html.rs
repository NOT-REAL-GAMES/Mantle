//! ECMAScript 2025 Annex B CreateHTML, using intrinsic yielding ToString.
//! https://262.ecma-international.org/16.0/#sec-createhtml
//! Only attribute U+0022 is escaped. No HTML parser or sanitizer is involved.
use super::*;

const METHODS: [(&str, &str, &str); 13] = [
    ("anchor", "a", "name"),
    ("big", "big", ""),
    ("blink", "blink", ""),
    ("bold", "b", ""),
    ("fixed", "tt", ""),
    ("fontcolor", "font", "color"),
    ("fontsize", "font", "size"),
    ("italics", "i", ""),
    ("link", "a", "href"),
    ("small", "small", ""),
    ("strike", "strike", ""),
    ("sub", "sub", ""),
    ("sup", "sup", ""),
];

#[derive(Clone, Debug)]
pub(super) struct HtmlString {
    body: Arc<[u16]>,
    attribute: Arc<[u16]>,
    output: Vec<u16>,
    tag: &'static str,
    position: usize,
    // 0: attribute, 1: body, 2: complete.
    phase: u8,
}
impl HtmlString {
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.body.len() * 2
            + self.attribute.len() * 2
            + self.output.capacity() * 2
    }
    fn append(&mut self, vm: &mut JsRuntime, units: &[u16]) -> Result<(), Fault> {
        vm.charge_category(units.len() as u64, ChargeKind::String)?;
        let required = self
            .output
            .len()
            .checked_add(units.len())
            .ok_or_else(|| JsError::Resource("CreateHTML string capacity exhausted".into()))?;
        if required > self.output.capacity() {
            let capacity = self
                .output
                .capacity()
                .checked_mul(2)
                .ok_or_else(|| JsError::Resource("CreateHTML string capacity exhausted".into()))?
                .max(64)
                .max(required);
            let bytes = (capacity - self.output.capacity())
                .checked_mul(2)
                .ok_or_else(|| JsError::Resource("CreateHTML string capacity exhausted".into()))?;
            // Growing a Vec may copy its current contents as well as the new
            // units. Meter that potential copy before reserving the storage.
            vm.charge_category(self.output.len() as u64, ChargeKind::String)?;
            vm.charge_bytes(bytes)?;
            self.output
                .try_reserve_exact(capacity - self.output.len())
                .map_err(|_| JsError::Resource("CreateHTML string allocation failed".into()))?;
            if self.output.capacity() > capacity {
                vm.charge_bytes((self.output.capacity() - capacity) * 2)?;
            }
        }
        self.output.extend_from_slice(units);
        Ok(())
    }
    fn step(&mut self, vm: &mut JsRuntime) -> Result<bool, Fault> {
        // At most 128 input units per native step, even for all-quote attributes.
        if self.phase == 0 {
            let end = (self.position + 128).min(self.attribute.len());
            while self.position < end {
                let unit = self.attribute[self.position];
                vm.charge_category(1, ChargeKind::String)?;
                if unit == 34 {
                    self.append(vm, &[38, 113, 117, 111, 116, 59])?;
                } else {
                    self.append(vm, &[unit])?;
                }
                self.position += 1;
            }
            if self.position == self.attribute.len() {
                self.append(vm, &[34, 62])?;
                self.position = 0;
                self.phase = 1;
                self.attribute = Arc::from([]);
            }
            return Ok(false);
        }
        if self.phase == 1 {
            let end = (self.position + 128).min(self.body.len());
            let body = self.body.clone();
            self.append(vm, &body[self.position..end])?;
            self.position = end;
            if end == self.body.len() {
                self.append(vm, &[60, 47])?;
                self.append(vm, &key(self.tag))?;
                self.append(vm, &[62])?;
                self.body = Arc::from([]);
                self.phase = 2;
            }
        }
        Ok(self.phase == 2)
    }
}

impl JsRuntime {
    pub(super) fn install_html_strings(&mut self) -> Result<(), JsError> {
        for (name, _, _) in METHODS {
            let function = self.builtin(&format!("String.prototype.{name}"))?;
            self.hidden(self.string_prototype, name, function)?;
        }
        Ok(())
    }
    pub(super) fn is_html_string_builtin(name: &str) -> bool {
        matches!(name, "[[html.init]]" | "[[html.step]]" | "[[html.finish]]")
            || name
                .strip_prefix("String.prototype.")
                .is_some_and(|name| METHODS.iter().any(|method| method.0 == name))
    }
    pub(super) fn call_html_string_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if let Some(method) = name.strip_prefix("String.prototype.") {
            // RequireObjectCoercible precedes both receiver and attribute conversion.
            if matches!(this, JsValue::Null | JsValue::Undefined) {
                return Err(
                    JsException::type_error("CreateHTML receiver is null or undefined").into(),
                );
            }
            let index = METHODS
                .iter()
                .position(|entry| entry.0 == method)
                .ok_or_else(|| JsError::Internal("unknown CreateHTML method".into()))?;
            let has_attribute = !METHODS[index].2.is_empty();
            let helper = self.html_string_helper(has_attribute)?;
            let init = self.builtin("[[html.init]]")?;
            let step = self.builtin("[[html.step]]")?;
            let finish = self.builtin("[[html.finish]]")?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    this,
                    if has_attribute {
                        args.first().cloned().unwrap_or(JsValue::Undefined)
                    } else {
                        JsValue::Undefined
                    },
                    init,
                    step,
                    finish,
                    JsValue::Number(index as f64),
                ],
                destination,
                false,
                host,
            );
        }
        let input = args.first().cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "[[html.init]]" => {
                let Some(JsValue::Number(index)) = args.get(2) else {
                    return Err(JsError::Internal("CreateHTML method missing".into()).into());
                };
                let Some(&(_, tag, attribute_name)) = METHODS.get(*index as usize) else {
                    return Err(JsError::Internal("invalid CreateHTML method".into()).into());
                };
                let JsValue::String(body) = input else {
                    return Err(
                        JsError::Internal("CreateHTML body was not converted".into()).into(),
                    );
                };
                let attribute = if attribute_name.is_empty() {
                    Arc::from([])
                } else {
                    let Some(JsValue::String(attribute)) = args.get(1) else {
                        return Err(JsError::Internal(
                            "CreateHTML attribute was not converted".into(),
                        )
                        .into());
                    };
                    attribute.clone()
                };
                let state = HtmlString {
                    body,
                    attribute,
                    output: vec![],
                    tag,
                    position: 0,
                    phase: u8::from(attribute_name.is_empty()),
                };
                let value = self.object(ObjectKind::HtmlString(Box::new(state)), None)?;
                let JsValue::Object(id) = value else {
                    unreachable!()
                };
                // Admit the state before retaining/growing its output, just like
                // subsequent chunks; no guest code or collection occurs here.
                let kind =
                    std::mem::replace(&mut self.get_object_mut(id)?.kind, ObjectKind::Ordinary);
                let ObjectKind::HtmlString(mut state) = kind else {
                    unreachable!()
                };
                let result = (|| {
                    state.append(self, &[60])?;
                    state.append(self, &key(tag))?;
                    if attribute_name.is_empty() {
                        state.append(self, &[62])?;
                    } else {
                        state.append(self, &[32])?;
                        state.append(self, &key(attribute_name))?;
                        state.append(self, &[61, 34])?;
                    }
                    Ok::<_, Fault>(())
                })();
                self.get_object_mut(id)?.kind = ObjectKind::HtmlString(state);
                result?;
                value
            }
            "[[html.step]]" | "[[html.finish]]" => {
                let JsValue::Object(id) = input else {
                    return Err(JsError::Internal("CreateHTML state missing".into()).into());
                };
                if name == "[[html.finish]]" {
                    let ObjectKind::HtmlString(state) = &self.get_object(id)?.kind else {
                        return Err(JsError::Internal("invalid CreateHTML state".into()).into());
                    };
                    if state.phase != 2 {
                        return Err(JsError::Internal("unfinished CreateHTML state".into()).into());
                    }
                    let length = state.output.len();
                    // Vec -> Arc copies before the result reaches a charged
                    // register. Admit this transient copy first; later register
                    // accounting is conservatively reclaimed by collection.
                    self.charge_category(length as u64, ChargeKind::String)?;
                    self.charge_bytes(
                        length
                            .checked_mul(2)
                            .and_then(|bytes| bytes.checked_add(16))
                            .ok_or_else(|| {
                                JsError::Resource("CreateHTML string capacity exhausted".into())
                            })?,
                    )?;
                    let ObjectKind::HtmlString(state) = &mut self.get_object_mut(id)?.kind else {
                        return Err(JsError::Internal("invalid CreateHTML state".into()).into());
                    };
                    JsValue::utf16(std::mem::take(&mut state.output))
                } else {
                    let kind =
                        std::mem::replace(&mut self.get_object_mut(id)?.kind, ObjectKind::Ordinary);
                    let ObjectKind::HtmlString(mut state) = kind else {
                        return Err(JsError::Internal("invalid CreateHTML state".into()).into());
                    };
                    let result = state.step(self);
                    self.get_object_mut(id)?.kind = ObjectKind::HtmlString(state);
                    JsValue::Boolean(result?)
                }
            }
            _ => return Err(JsError::Internal("unknown CreateHTML helper".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn html_string_helper(&mut self, attribute: bool) -> Result<JsValue, JsError> {
        let name = if attribute {
            "[[CreateHTMLAttribute]]"
        } else {
            "[[CreateHTML]]"
        };
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let params = ["receiver", "attribute", "init", "step", "finish", "method"];
        let mut code: Vec<_> = params
            .iter()
            .enumerate()
            .map(|(index, name)| I::GetName {
                dst: index as u16,
                name: (*name).into(),
            })
            .collect();
        code.push(I::Constant {
            dst: 6,
            value: JsConstant::Undefined,
        });
        code.push(I::ToString { dst: 0, value: 0 });
        if attribute {
            code.push(I::ToString { dst: 1, value: 1 });
        }
        code.push(I::Call {
            dst: 0,
            callee: 2,
            this: 6,
            args: vec![0, 1, 5],
        });
        let next = code.len();
        code.extend([
            I::Call {
                dst: 7,
                callee: 3,
                this: 6,
                args: vec![0],
            },
            I::JumpIfFalse {
                condition: 7,
                target: next,
            },
            I::Call {
                dst: 0,
                callee: 4,
                this: 6,
                args: vec![0],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_are_bounded_and_capacity_is_admitted_before_growth() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut state = HtmlString {
            body: Arc::from([]),
            attribute: vec![34; 512].into(),
            output: vec![],
            tag: "a",
            position: 0,
            phase: 0,
        };
        vm.charge_bytes(state.heap_bytes()).unwrap();
        assert!(!state.step(&mut vm).unwrap());
        assert_eq!(state.position, 128);
        assert_eq!(state.output.len(), 128 * 6);
        let length = state.output.len();
        let capacity = state.output.capacity();
        vm.limits.heap_bytes = vm.stats.owned_heap_bytes;
        let large = vec![0; capacity + 1];
        assert!(matches!(
            state.append(&mut vm, &large),
            Err(Fault::Fatal(JsError::Resource(_)))
        ));
        assert_eq!(state.output.len(), length);
        assert_eq!(state.output.capacity(), capacity);
    }
}
