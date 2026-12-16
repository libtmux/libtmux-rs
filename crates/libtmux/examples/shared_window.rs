//! Share a build pane between independent sessions and keep the review window selected.

use std::error::Error;

use libtmux::blocking::{Server, Session, Window};
use libtmux::{NewSession, NewWindow};

fn share_at(window: &Window, session: &Session, index: i32) -> Result<(), Box<dyn Error>> {
    match session.window_at(index)? {
        Some(existing) if existing.id() == window.id() => Ok(()),
        Some(_) => Err(format!("another window occupies index {index}").into()),
        None => Ok(window.link_to_detached(session, Some(index))?),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    Server::try_with_temporary(|server| -> Result<(), Box<dyn Error>> {
        server.try_with_session(
            NewSession::new("work"),
            |work| -> Result<(), Box<dyn Error>> {
                server.try_with_session(
                    NewSession::new("review"),
                    |review| -> Result<(), Box<dyn Error>> {
                        let current = review
                            .active_window()?
                            .ok_or("review has no current window")?;
                        let first = current
                            .index()
                            .checked_add(1)
                            .ok_or("no free review index")?;
                        let second = first.checked_add(1).ok_or("no second review index")?;
                        let build = work.new_window(NewWindow::new("build"))?;
                        let pane = build.active_pane()?.ok_or("build has no pane")?;

                        share_at(&build, review, first)?;
                        share_at(&build, review, first)?;
                        let mut link = review.window_at(first)?.ok_or("missing build link")?.link();
                        link.move_to_detached(review, second)?;
                        let selected = review
                            .active_window()?
                            .ok_or("review has no current window")?;
                        assert_eq!(selected.id(), current.id());
                        link.unlink()?;

                        let surviving = work
                            .window_at(build.index())?
                            .ok_or("missing work window")?;
                        assert_eq!(
                            surviving.active_pane()?.ok_or("missing build pane")?.id(),
                            pane.id()
                        );
                        Ok(())
                    },
                )?;
                Ok(())
            },
        )?;
        Ok(())
    })?;
    println!("build pane survived the review link");
    Ok(())
}
