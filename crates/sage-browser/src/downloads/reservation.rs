use std::path::{Path, PathBuf};

#[cfg(any(test, feature = "test-support"))]
use super::io;
#[cfg(windows)]
use super::io::Deadline;
use super::{io::Destination, placeholder::Placeholder};

#[derive(Debug)]
pub struct Reservation {
    path: PathBuf,
    #[cfg_attr(
        not(windows),
        expect(
            dead_code,
            reason = "Windows staging publishes under the original name"
        )
    )]
    name: String,
    #[cfg(windows)]
    staging: Option<super::staging::Staging>,
    #[cfg(windows)]
    preserve_staging: bool,
    placeholder: Option<Placeholder>,
    destination: Option<Destination>,
}

impl Reservation {
    #[cfg(any(test, feature = "test-support"))]
    pub fn adopt(placeholder: Placeholder, name: &str) -> Self {
        let destination = io::acquire(placeholder.path.parent().unwrap()).unwrap();
        Self::on_destination(placeholder, name, destination)
    }

    pub fn on_destination(placeholder: Placeholder, name: &str, destination: Destination) -> Self {
        Self {
            path: placeholder.path.clone(),
            name: name.to_owned(),
            #[cfg(windows)]
            staging: None,
            #[cfg(windows)]
            preserve_staging: false,
            placeholder: Some(placeholder),
            destination: Some(destination),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(windows)]
    pub fn handoff(&mut self) -> bool {
        if self.staging.is_some() {
            return false;
        }
        self.staging = self
            .path
            .parent()
            .and_then(|folder| super::staging::Staging::create(folder).ok());
        self.staging.is_some()
    }

    #[cfg(windows)]
    pub fn writer_path(&self) -> &Path {
        &self
            .staging
            .as_ref()
            .expect("silent download must stage before handoff")
            .path
    }

    #[cfg(windows)]
    pub fn completed(mut self) -> Self {
        self.preserve_staging = true;
        self
    }

    #[cfg(windows)]
    pub(crate) fn publish_until(mut self, deadline: Deadline) -> std::io::Result<PathBuf> {
        let staging = self
            .staging
            .take()
            .ok_or_else(|| std::io::Error::other("download was not staged"))?;
        deadline.check()?;
        let _ = self.placeholder.take().and_then(Placeholder::retire);
        deadline.check()?;
        let folder = self
            .path
            .parent()
            .and_then(|path| super::folder::admit_folder_before(path, deadline))
            .ok_or_else(|| std::io::Error::other("download folder unavailable"))?;
        deadline.check()?;
        let path = staging.publish(
            &folder,
            &self.name,
            super::staging::PublishMode::Unique,
            deadline,
        )?;
        staging.cleanup();
        deadline.check()?;
        Ok(path)
    }

    #[cfg(all(windows, any(test, feature = "test-support")))]
    pub fn publish(self) -> std::io::Result<PathBuf> {
        self.publish_until(io::test_deadline())
    }

    #[cfg(all(windows, any(test, feature = "test-support")))]
    pub fn publish_off_thread(
        self,
        completed: impl FnOnce(std::io::Result<PathBuf>) + Send + 'static,
    ) -> bool {
        self.publish_if(
            || true,
            move |result| {
                completed(result.and_then(|path| {
                    path.ok_or_else(|| std::io::Error::other("download canceled"))
                }))
            },
        )
    }

    #[cfg(windows)]
    pub fn publish_if(
        mut self,
        claim: impl FnOnce() -> bool + Send + 'static,
        completed: impl FnOnce(std::io::Result<Option<PathBuf>>) + Send + 'static,
    ) -> bool {
        self.preserve_staging = true;
        let destination = self
            .destination
            .as_ref()
            .expect("reservation owns its destination lane")
            .operation();
        destination.run(
            move |_, deadline| {
                if let Err(error) = deadline.check() {
                    self.staging.take();
                    return Err(error);
                }
                if !claim() {
                    self.preserve_staging = deadline.check().is_err();
                    drop(self);
                    return Ok(None);
                }
                self.publish_until(deadline).map(Some)
            },
            completed,
            |_| {},
        )
    }

    #[cfg(test)]
    pub fn keep(mut self) {
        if let Some(placeholder) = self.placeholder.take() {
            self.destination
                .take()
                .unwrap()
                .cleanup(move |_| drop(placeholder));
        }
    }

    #[cfg(windows)]
    pub fn discard(mut self) {
        if let Some(placeholder) = self.placeholder.take() {
            placeholder.delete_if_empty();
        }
        if let Some(staging) = self.staging.take() {
            staging.cleanup();
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let placeholder = self.placeholder.take();
        #[cfg(windows)]
        let staging = self.staging.take();
        #[cfg(windows)]
        let staging = if self.preserve_staging { None } else { staging };
        #[cfg(windows)]
        if placeholder.is_none() && staging.is_none() {
            return;
        }
        #[cfg(not(windows))]
        if placeholder.is_none() {
            return;
        }
        self.destination.take().unwrap().cleanup(move |deadline| {
            if let Some(placeholder) = placeholder
                && deadline.check().is_ok()
            {
                placeholder.delete_if_empty();
            }
            #[cfg(windows)]
            if let Some(staging) = staging {
                staging.cleanup();
            }
        });
    }
}
