use crate::attachment::AttachmentLease;

impl AttachmentLease {
    pub(in crate::attachment) fn release_developer_resources(&self) {
        self.developer.release_ungranted();
    }

    pub(in crate::attachment) fn sleep_developer_resources(&self, lane: Option<u64>) {
        if lane.is_none_or(|lane| lane == self.resource_generation()) {
            self.developer.sleep();
        }
    }
}
