//! Read-only uncaught-value diagnostics. Never execute guest property accessors.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsExceptionInfo {
    pub value_type: &'static str,
    /// Nearest intrinsic Error prototype in the actual prototype chain. This
    /// does not trust mutable `name`, `constructor`, or constructor-name fields.
    pub intrinsic_error_type: Option<String>,
    pub name: Option<String>,
    pub message: Option<String>,
    pub text_truncated: bool,
    pub prototype_depth_exceeded: bool,
}

impl JsRuntime {
    /// Inspect an uncaught value before another collection. Only bounded string
    /// data properties are copied; getters and conversion hooks never run.
    /// Intrinsic identity is diagnostic information, not a brand assertion:
    /// an ordinary object can deliberately inherit an Error prototype.
    pub fn inspect_exception(&self, value: &JsValue) -> JsExceptionInfo {
        let mut result = JsExceptionInfo {
            value_type: self.type_of(value),
            intrinsic_error_type: None,
            name: None,
            message: None,
            text_truncated: false,
            prototype_depth_exceeded: false,
        };
        let JsValue::Object(id) = value else {
            return result;
        };
        let mut current = Some(*id);
        for _ in 0..128 {
            let Some(id) = current else { break };
            if let Some((name, _)) = self
                .error_prototypes
                .iter()
                .find(|(_, prototype)| **prototype == id)
            {
                result.intrinsic_error_type = Some(name.clone());
                current = None;
                break;
            }
            let Ok(object) = self.get_object(id) else {
                current = None;
                break;
            };
            current = object.prototype;
        }
        result.prototype_depth_exceeded = current.is_some();
        for (field, destination) in [("name", &mut result.name), ("message", &mut result.message)] {
            if let Ok(Some(property)) = self.descriptor(*id, &key(field))
                && !property.accessor
                && let JsValue::String(value) = property.value
            {
                result.text_truncated |= value.len() > 1024;
                *destination = Some(String::from_utf16_lossy(&value[..value.len().min(1024)]));
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intrinsic_exception_identity_ignores_mutable_names_and_constructor_fields() {
        let mut runtime = JsRuntime::new(JsLimits::default());
        let error = runtime.error_object("TypeError", "actual error").unwrap();
        runtime
            .define_property(&error, "name", JsValue::string("RangeError"))
            .unwrap();
        runtime
            .define_property(&error, "constructor", JsValue::Undefined)
            .unwrap();
        let details = runtime.inspect_exception(&error);
        assert_eq!(details.intrinsic_error_type.as_deref(), Some("TypeError"));
        assert_eq!(details.name.as_deref(), Some("RangeError"));
        let fake = runtime.create_object().unwrap();
        runtime
            .define_property(&fake, "name", JsValue::string("TypeError"))
            .unwrap();
        assert_eq!(runtime.inspect_exception(&fake).intrinsic_error_type, None);
        assert_eq!(
            runtime
                .inspect_exception(&JsValue::string("TypeError"))
                .value_type,
            "string"
        );
    }

    #[test]
    fn exception_inspection_never_calls_getters_and_bounds_diagnostic_strings() {
        let mut runtime = JsRuntime::new(JsLimits::default());
        let error = runtime
            .error_object("RangeError", &"x".repeat(4096))
            .unwrap();
        let JsValue::Object(id) = error else {
            unreachable!()
        };
        runtime
            .get_object_mut(id)
            .unwrap()
            .properties
            .push(Property {
                key: key("name"),
                value: JsValue::Undefined,
                getter: Some(JsValue::HostFunction("must-not-run".into())),
                setter: None,
                accessor: true,
                writable: false,
                enumerable: false,
                configurable: true,
            });
        let instructions = runtime.stats().instructions;
        let details = runtime.inspect_exception(&JsValue::Object(id));
        assert_eq!(details.name, None);
        assert_eq!(details.intrinsic_error_type.as_deref(), Some("RangeError"));
        assert_eq!(details.message.as_ref().map(String::len), Some(1024));
        assert!(details.text_truncated);
        assert_eq!(runtime.stats().instructions, instructions);
    }
}
