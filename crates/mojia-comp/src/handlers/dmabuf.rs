use smithay::{
    delegate_dmabuf,
    wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
    backend::allocator::dmabuf::Dmabuf,
};
use tracing::warn;

use crate::state::Mojia;

impl DmabufHandler for Mojia {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        match self.backend.as_ref() {
            Some(backend) => backend.import_dmabuf(&dmabuf, notifier),
            None => {
                warn!("后端尚未就绪，拒绝 dmabuf");
                notifier.failed();
            }
        }
    }
}

delegate_dmabuf!(Mojia);
