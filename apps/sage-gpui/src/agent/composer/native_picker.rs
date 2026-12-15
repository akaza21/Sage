//! Re-exports for the persistent user-attached image filename registry.

pub(in crate::agent) use super::attachment_names::{
    lookup_attached_image_name, lookup_attached_image_name_for_data_url,
    remember_attached_image_name,
};
