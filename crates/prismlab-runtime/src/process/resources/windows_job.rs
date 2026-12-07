//! An unconstrained observation Job assigned before the existing containment
//! wrapper resumes its suspended child. Failures disable observation only.

use std::{
    any::Any,
    io,
    os::windows::io::{AsRawHandle, BorrowedHandle},
    sync::Arc,
};

use process_wrap::std::{ChildWrapper, CommandWrap, CommandWrapper};

use super::OwnedProcessView;

#[derive(Debug)]
pub(in crate::process) struct ResourceJob;

impl CommandWrapper for ResourceJob {
    fn wrap_child(
        &mut self,
        child: Box<dyn ChildWrapper>,
        _core: &CommandWrap,
    ) -> io::Result<Box<dyn ChildWrapper>> {
        let job = child.process_handle().and_then(|handle| {
            let job = win32job::Job::create().ok()?;
            job.assign_process(handle.as_raw_handle() as isize).ok()?;
            Some(Arc::new(job))
        });
        let view = OwnedProcessView::from_job(child.id(), job);
        Ok(Box::new(ResourceChild {
            child,
            lifetime: Lifetime(view.clone()),
            view,
        }))
    }
}

#[derive(Debug)]
struct Lifetime(OwnedProcessView);
impl Drop for Lifetime {
    fn drop(&mut self) {
        self.0.ended();
    }
}

#[derive(Debug)]
struct ResourceChild {
    child: Box<dyn ChildWrapper>,
    view: OwnedProcessView,
    lifetime: Lifetime,
}

impl ChildWrapper for ResourceChild {
    fn inner(&self) -> &dyn ChildWrapper {
        self.child.as_ref()
    }
    fn inner_mut(&mut self) -> &mut dyn ChildWrapper {
        self.child.as_mut()
    }
    fn into_inner(self: Box<Self>) -> Box<dyn ChildWrapper> {
        let Self {
            child, lifetime, ..
        } = *self;
        drop(lifetime);
        child
    }
    fn process_handle(&self) -> Option<BorrowedHandle<'_>> {
        self.child.process_handle()
    }
}

pub(super) fn view(child: &dyn ChildWrapper) -> Option<OwnedProcessView> {
    let mut current = child;
    loop {
        if let Some(owner) = (current as &dyn Any).downcast_ref::<ResourceChild>() {
            return Some(owner.view.clone());
        }
        let next = current.inner();
        if std::ptr::addr_eq(std::ptr::from_ref(current), std::ptr::from_ref(next)) {
            return None;
        }
        current = next;
    }
}
