use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler, CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use crate::{
    grabs::resize_grab,
    handlers::xdg_shell,
    state::{ClientState, Mojia},
};

impl CompositorHandler for Mojia {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        // 我们的普通客户端用 ClientState；XWayland 自己插入的客户端用
        // XWaylandClientData（smithay 内部类型），两边的 compositor_state 等价。
        if let Some(state) = client.get_data::<ClientState>() {
            &state.compositor_state
        } else if let Some(state) =
            client.get_data::<smithay::xwayland::XWaylandClientData>()
        {
            &state.compositor_state
        } else {
            panic!("未知的客户端数据类型")
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);

        if !is_sync_subsurface(surface) {
            // 找到根表面（subsurface 的 commit 要归到所属窗口）
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }

            if let Some(window) = self.window_for_surface(&root) {
                self.client_commits += 1;
                window.on_commit();

                // Shell 组件：标题里带 token 的窗口在这里被"提升"（首次提交才知道标题）
                if self.maybe_promote(&window) {
                    self.mark_dirty();
                } else if self.is_component(&window) {
                    // 组件自己提交了新尺寸（Dock/切换器/通知是自适应的）→ 重新排版
                    self.layout_components();
                    // 组件：重新确认 activated（+ 键盘型组件重新确认焦点）
                    self.refocus_component_keyboard(&window);
                } else {
                    // 浮动窗口的尺寸由客户端决定，这里跟上
                    self.on_window_commit(&window);
                }
                // 客户端提交了新内容：需要重绘
                self.mark_dirty();
            }
        }

        // 输入法候选窗自己提交了新内容（候选翻页、补全变化）
        if self
            .ime_popup
            .as_ref()
            .is_some_and(|popup| popup.wl_surface() == surface)
        {
            self.mark_dirty();
        }

        xdg_shell::handle_commit(&self.windows, surface);
        self.handle_popup_commit(surface);
        resize_grab::handle_commit(&mut self.space, surface);

        // 面板/Dock 的 layer surface：补发初始 configure、重排工作区
        crate::handlers::layer_shell::handle_commit(self, surface);
    }
}

impl BufferHandler for Mojia {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Mojia {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Mojia);
delegate_shm!(Mojia);
