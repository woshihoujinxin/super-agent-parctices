//! super-agent core library (skeleton).

/// 人类需要关注的全部接口面：输入需求 + 验收产出物。
pub const HUMAN_SURFACE: &str = "input + deliverable";

/// 项目遵循的核心原则。
pub fn vision() -> &'static str {
    "人类只负责输入与验收，其余交给 Agent。"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_surface_stays_minimal() {
        assert_eq!(HUMAN_SURFACE, "input + deliverable");
    }
}
