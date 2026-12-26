#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolverPlan {
    pub domestic_upstreams: Vec<String>,
    pub foreign_upstreams: Vec<String>,
    pub default_group: ResolverGroup,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResolverGroup {
    Domestic,
    #[default]
    Foreign,
}

impl ResolverPlan {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.domestic_upstreams.is_empty() || self.foreign_upstreams.is_empty() {
            return Err("resolver groups must both have an upstream");
        }
        Ok(())
    }
}
