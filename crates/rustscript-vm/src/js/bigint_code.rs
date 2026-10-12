use super::*;
impl JsRuntime {
    pub(in crate::js::runtime) fn bigint_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[BigIntOperation]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        use JsInstruction as I;
        self.save_helper(
            name.into(),
            vec!["state".into(), "terminal".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "state".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "terminal".into(),
                },
                I::Constant {
                    dst: 2,
                    value: JsConstant::Undefined,
                },
                I::Constant {
                    dst: 3,
                    value: JsConstant::Boolean(false),
                },
                I::Call {
                    dst: 4,
                    callee: 1,
                    this: 2,
                    args: vec![0, 3],
                },
                I::JumpIfFalse {
                    condition: 4,
                    target: 4,
                },
                I::Constant {
                    dst: 3,
                    value: JsConstant::Boolean(true),
                },
                I::Call {
                    dst: 4,
                    callee: 1,
                    this: 2,
                    args: vec![0, 3],
                },
                I::Return { value: 4 },
            ],
            5,
        )
    }
}
