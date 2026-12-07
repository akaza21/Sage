pub(crate) mod persistence;
pub(crate) mod restore {
    #[cfg(test)]
    pub(crate) use sage_workbench_store::workbench::restore::MAX_RESOURCE_TABS;
    pub(crate) use sage_workbench_store::workbench::restore::validate_tab_projection;
}
