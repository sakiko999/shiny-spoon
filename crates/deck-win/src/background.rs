mod video;
use crate::apps::load_image_wic;
use crate::shaders;
use crate::win_util::transparency_enabled;
use deck_core::assets::read_background_text;
use deck_core::model::{BackgroundConfig, BackgroundKind, BgQuality, BuiltinPreset, CustomBgType};
use deck_core::obj::{Mesh, Vertex3D};
use smooth_compose::effect::Effect;
use smooth_compose::glass::ui_color;
use smooth_compose::{Bitmap, Gfx, Layer};
use smooth_shapes::color::{accent as extract_accent, Color};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use video::VideoSession;
use windows::core::{h, s, w, Interface, PCSTR};
use windows::Foundation::Size;
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_D24_UNORM_S8_UINT,
    DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::WinRT::Composition::ICompositorInterop;
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectSourceParameter, CompositionStretch, ContainerVisual,
    SpriteVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameConstants {
    i_time: f32,
    i_page: f32,
    i_res: [f32; 2],
    i_mouse: [f32; 2],
    i_pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ModelConstants {
    mvp: [f32; 16],
    model: [f32; 16],
    eye_time: [f32; 4],
}

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const c_void,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const c_void,
    p_include: *const c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut *mut c_void,
    pp_error_msgs: *mut *mut c_void,
) -> i32;

fn compile_hlsl(source: &str, entry: &str, target: &str) -> Result<Vec<u8>, String> {
    unsafe {
        let dll = LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| format!("d3dcompiler_47.dll unavailable: {}", e.message()))?;
        let proc = GetProcAddress(dll, s!("D3DCompile"))
            .ok_or_else(|| "D3DCompile symbol not found".to_string())?;
        let d3d_compile: D3DCompileFn = std::mem::transmute(proc);

        let entry_c = std::ffi::CString::new(entry).unwrap();
        let target_c = std::ffi::CString::new(target).unwrap();
        let mut code_ptr: *mut c_void = std::ptr::null_mut();
        let mut err_ptr: *mut c_void = std::ptr::null_mut();

        let hr = d3d_compile(
            source.as_ptr() as *const c_void,
            source.len(),
            c"smoothdeck.hlsl".as_ptr() as *const u8,
            std::ptr::null(),
            std::ptr::null(),
            entry_c.as_ptr() as *const u8,
            target_c.as_ptr() as *const u8,
            0,
            0,
            &mut code_ptr,
            &mut err_ptr,
        );

        if hr < 0 {
            let msg = if !err_ptr.is_null() {
                let err_blob: ID3DBlob = ID3DBlob::from_raw(err_ptr);
                let ptr = err_blob.GetBufferPointer() as *const u8;
                let len = err_blob.GetBufferSize();
                String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len))
                    .trim()
                    .to_string()
            } else {
                format!("HLSL compile error 0x{hr:08x}")
            };
            if !code_ptr.is_null() {
                let _ = ID3DBlob::from_raw(code_ptr);
            }
            return Err(msg);
        }
        if !err_ptr.is_null() {
            let _ = ID3DBlob::from_raw(err_ptr);
        }
        let blob: ID3DBlob = ID3DBlob::from_raw(code_ptr);
        let ptr = blob.GetBufferPointer() as *const u8;
        let len = blob.GetBufferSize();
        Ok(std::slice::from_raw_parts(ptr, len).to_vec())
    }
}

struct RenderShared {
    visible: AtomicBool,
    stop: AtomicBool,
    parallax: AtomicBool,
    mouse_xy: AtomicU64,
    frame_ms: AtomicU32,
    wake_mu: Mutex<()>,
    wake_cv: Condvar,
}

impl RenderShared {
    fn new(visible: bool, parallax: bool, target_fps: u32) -> Arc<Self> {
        let frame_ms = (1000 / target_fps.clamp(15, 120)).max(8);
        Arc::new(Self {
            visible: AtomicBool::new(visible),
            stop: AtomicBool::new(false),
            parallax: AtomicBool::new(parallax),
            mouse_xy: AtomicU64::new(pack_xy(0.5, 0.5)),
            frame_ms: AtomicU32::new(frame_ms),
            wake_mu: Mutex::new(()),
            wake_cv: Condvar::new(),
        })
    }

    fn set_visible(&self, visible: bool) {
        if !self.visible.swap(visible, Ordering::AcqRel) && visible {
            self.wake();
        }
    }

    fn signal_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        // Synchronize with the final predicate check before the worker sleeps.
        let _guard = self.wake_mu.lock().unwrap_or_else(|e| e.into_inner());
        self.wake_cv.notify_one();
    }

    fn wait_until_active(&self) -> bool {
        let guard = self.wake_mu.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = self
            .wake_cv
            .wait_while(guard, |_| {
                !self.visible.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire)
            })
            .unwrap_or_else(|e| e.into_inner());
        !self.stop.load(Ordering::Acquire)
    }
}

fn pack_xy(x: f32, y: f32) -> u64 {
    ((x.to_bits() as u64) << 32) | (y.to_bits() as u64)
}

fn unpack_xy(v: u64) -> (f32, f32) {
    (f32::from_bits((v >> 32) as u32), f32::from_bits(v as u32))
}

struct ModelPipeline {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    vb: ID3D11Buffer,
    ib: ID3D11Buffer,
    index_count: u32,
    cb: ID3D11Buffer,
    dsv: ID3D11DepthStencilView,
    _depth_tex: ID3D11Texture2D,
    raster: ID3D11RasterizerState,
    dss: ID3D11DepthStencilState,
}

struct GpuCore {
    _device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    rtv: ID3D11RenderTargetView,
    bg_vs: ID3D11VertexShader,
    bg_ps: ID3D11PixelShader,
    frame_cb: ID3D11Buffer,
    model: Option<ModelPipeline>,
    width: u32,
    height: u32,
    time: f32,
}

// D3D11 immediate device context is exclusively owned and driven on the single GPU worker thread after creation.
unsafe impl Send for GpuCore {}

impl GpuCore {
    fn create(
        gfx: &Rc<Gfx>,
        display_w: u32,
        display_h: u32,
        render_w: u32,
        render_h: u32,
        ps_source: &str,
        mesh: Option<&Mesh>,
    ) -> Result<(Self, SpriteVisual), String> {
        let w = render_w.max(320);
        let h = render_h.max(180);

        let (device, ctx) = create_d3d_device()?;
        let dxgi_dev: IDXGIDevice = device.cast().map_err(|e| e.message())?;
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory1().map_err(|e| e.message())? };

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swap_chain = unsafe {
            factory
                .CreateSwapChainForComposition(&dxgi_dev, &sc_desc, None)
                .map_err(|e| format!("CreateSwapChainForComposition failed: {}", e.message()))?
        };

        let back_buf: ID3D11Texture2D =
            unsafe { swap_chain.GetBuffer(0).map_err(|e| e.message())? };
        let mut rtv = None;
        unsafe {
            device
                .CreateRenderTargetView(&back_buf, None, Some(&mut rtv))
                .map_err(|e| e.message())?;
        }
        let rtv = rtv.ok_or_else(|| "RTV creation returned None".to_string())?;

        let vs_bytes = compile_hlsl(shaders::FULLSCREEN_VS, "main", "vs_5_0")?;
        let ps_bytes = compile_hlsl(ps_source, "main", "ps_5_0")?;
        let mut bg_vs = None;
        let mut bg_ps = None;
        unsafe {
            device
                .CreateVertexShader(&vs_bytes, None, Some(&mut bg_vs))
                .map_err(|e| e.message())?;
            device
                .CreatePixelShader(&ps_bytes, None, Some(&mut bg_ps))
                .map_err(|e| e.message())?;
        }
        let bg_vs = bg_vs.ok_or("bg_vs None")?;
        let bg_ps = bg_ps.ok_or("bg_ps None")?;

        let frame_cb =
            create_constant_buffer(&device, std::mem::size_of::<FrameConstants>() as u32)?;
        let model = match mesh {
            Some(m) => Some(create_model_pipeline(&device, w, h, m)?),
            None => None,
        };

        // Bind adaptive-resolution swapchain stretched by DWM hardware compositor to full screen.
        let interop: ICompositorInterop = gfx.compositor.cast().map_err(|e| e.message())?;
        let surface = unsafe {
            interop
                .CreateCompositionSurfaceForSwapChain(&swap_chain)
                .map_err(|e| format!("CreateCompositionSurfaceForSwapChain: {}", e.message()))?
        };
        let brush = gfx
            .compositor
            .CreateSurfaceBrushWithSurface(&surface)
            .map_err(|e| e.message())?;
        brush
            .SetStretch(CompositionStretch::Fill)
            .map_err(|e| e.message())?;
        let visual = gfx
            .compositor
            .CreateSpriteVisual()
            .map_err(|e| e.message())?;
        visual.SetBrush(&brush).map_err(|e| e.message())?;
        visual
            .SetSize(Vector2 {
                X: display_w as f32,
                Y: display_h as f32,
            })
            .map_err(|e| e.message())?;

        Ok((
            Self {
                _device: device,
                ctx,
                swap_chain,
                rtv,
                bg_vs,
                bg_ps,
                frame_cb,
                model,
                width: w,
                height: h,
                time: 0.0,
            },
            visual,
        ))
    }

    fn render(&mut self, dt: f32, mouse: (f32, f32)) {
        self.time += dt;
        // Background stays stationary across page flips (`i_page = 0.0`).
        let fc = FrameConstants {
            i_time: self.time,
            i_page: 0.0,
            i_res: [self.width as f32, self.height as f32],
            i_mouse: [mouse.0, mouse.1],
            i_pad: [0.0, 0.0],
        };
        update_cb(&self.ctx, &self.frame_cb, &fc);

        unsafe {
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            let rtvs = [Some(self.rtv.clone())];
            let dsv_opt = self.model.as_ref().map(|m| m.dsv.clone());
            self.ctx.OMSetRenderTargets(Some(&rtvs), dsv_opt.as_ref());
            if let Some(ref dsv) = dsv_opt {
                self.ctx
                    .ClearDepthStencilView(dsv, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            }

            self.ctx.IASetInputLayout(None);
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.bg_vs, None);
            self.ctx.PSSetShader(&self.bg_ps, None);
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.frame_cb.clone())]));
            self.ctx.Draw(3, 0);

            if let Some(ref m) = self.model {
                let aspect = self.width as f32 / self.height.max(1) as f32;
                let angle_y = self.time * 0.48 + (mouse.0 - 0.5) * 2.4;
                let angle_x = 0.25 + (mouse.1 - 0.5) * 1.4;
                let model_mat = mat4_mul(mat4_rot_x(angle_x), mat4_rot_y(angle_y));
                let eye = [0.0f32, 0.2, 3.35];
                let view = mat4_look_at(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
                let proj = mat4_perspective(45.0f32.to_radians(), aspect, 0.1, 100.0);
                let vp_mat = mat4_mul(view, proj);
                let mvp = mat4_mul(model_mat, vp_mat);

                let mc = ModelConstants {
                    mvp,
                    model: model_mat,
                    eye_time: [eye[0], eye[1], eye[2], self.time],
                };
                update_cb(&self.ctx, &m.cb, &mc);

                self.ctx.RSSetState(&m.raster);
                self.ctx.OMSetDepthStencilState(&m.dss, 0);
                self.ctx.IASetInputLayout(&m.input_layout);
                let stride = std::mem::size_of::<Vertex3D>() as u32;
                let offset = 0u32;
                self.ctx.IASetVertexBuffers(
                    0,
                    1,
                    Some(&Some(m.vb.clone())),
                    Some(&stride),
                    Some(&offset),
                );
                self.ctx.IASetIndexBuffer(&m.ib, DXGI_FORMAT_R32_UINT, 0);
                self.ctx.VSSetShader(&m.vs, None);
                self.ctx
                    .VSSetConstantBuffers(0, Some(&[Some(m.cb.clone())]));
                self.ctx.PSSetShader(&m.ps, None);
                self.ctx
                    .PSSetConstantBuffers(0, Some(&[Some(m.cb.clone())]));
                self.ctx.DrawIndexed(m.index_count, 0, 0);
                self.ctx.RSSetState(None);
                self.ctx.OMSetDepthStencilState(None, 0);
            }

            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
        }
    }
}

struct ThreadedShader {
    visual: SpriteVisual,
    shared: Arc<RenderShared>,
    thread: Option<JoinHandle<()>>,
}

impl ThreadedShader {
    fn start(
        mut core: GpuCore,
        visual: SpriteVisual,
        visible: bool,
        parallax: bool,
        target_fps: u32,
    ) -> Self {
        // Render frame 0 synchronously so there is zero blank flash on first open/switch.
        core.render(0.0, (0.5, 0.5));
        let shared = RenderShared::new(visible, parallax, target_fps);
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("smoothdeck-gpu".into())
            .spawn(move || {
                let mut last = Instant::now();
                while !s.stop.load(Ordering::Acquire) {
                    if !s.visible.load(Ordering::Acquire) {
                        if !s.wait_until_active() {
                            break;
                        }
                        last = Instant::now();
                        continue;
                    }
                    let now = Instant::now();
                    let dt = now
                        .saturating_duration_since(last)
                        .as_secs_f32()
                        .clamp(0.0, 0.08);
                    last = now;
                    let mouse = if s.parallax.load(Ordering::Acquire) {
                        unpack_xy(s.mouse_xy.load(Ordering::Acquire))
                    } else {
                        (0.5, 0.5)
                    };
                    core.render(dt, mouse);

                    let ms = s.frame_ms.load(Ordering::Acquire);
                    if ms <= 20 {
                        // VSync-paced to DWM composition clock for butter-smooth 60+ fps.
                        let ok = unsafe { DwmFlush().is_ok() };
                        if !ok {
                            std::thread::sleep(Duration::from_millis(ms as u64));
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(ms as u64));
                    }
                }
            })
            .ok();

        Self {
            visual,
            shared,
            thread,
        }
    }
}

impl Drop for ThreadedShader {
    fn drop(&mut self) {
        self.shared.signal_stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn create_d3d_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    unsafe {
        let mut last = String::new();
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let mut dev = None;
            let mut ctx = None;
            match D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            ) {
                Ok(()) => {
                    if let (Some(d), Some(c)) = (dev, ctx) {
                        return Ok((d, c));
                    }
                }
                Err(e) => last = e.message(),
            }
        }
        Err(format!("D3D11CreateDevice failed: {last}"))
    }
}

fn create_constant_buffer(device: &ID3D11Device, byte_width: u32) -> Result<ID3D11Buffer, String> {
    let aligned = (byte_width + 15) & !15;
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: aligned,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buf = None;
    unsafe {
        device
            .CreateBuffer(&desc, None, Some(&mut buf))
            .map_err(|e| e.message())?;
    }
    buf.ok_or_else(|| "constant buffer None".to_string())
}

fn update_cb<T: Copy>(ctx: &ID3D11DeviceContext, cb: &ID3D11Buffer, val: &T) {
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if ctx
            .Map(cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .is_ok()
            && !mapped.pData.is_null()
        {
            std::ptr::copy_nonoverlapping(
                val as *const T as *const u8,
                mapped.pData as *mut u8,
                std::mem::size_of::<T>(),
            );
            ctx.Unmap(cb, 0);
        }
    }
}

fn create_model_pipeline(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    mesh: &Mesh,
) -> Result<ModelPipeline, String> {
    let vs_bytes = compile_hlsl(shaders::MODEL3D_VS, "main", "vs_5_0")?;
    let ps_bytes = compile_hlsl(shaders::MODEL3D_PS, "main", "ps_5_0")?;
    unsafe {
        let mut vs = None;
        let mut ps = None;
        device
            .CreateVertexShader(&vs_bytes, None, Some(&mut vs))
            .map_err(|e| e.message())?;
        device
            .CreatePixelShader(&ps_bytes, None, Some(&mut ps))
            .map_err(|e| e.message())?;
        let vs = vs.ok_or("model vs None")?;
        let ps = ps.ok_or("model ps None")?;

        let elements = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(c"POSITION".as_ptr() as *const u8),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(c"NORMAL".as_ptr() as *const u8),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 12,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut input_layout = None;
        device
            .CreateInputLayout(&elements, &vs_bytes, Some(&mut input_layout))
            .map_err(|e| e.message())?;
        let input_layout = input_layout.ok_or("input_layout None")?;

        let vb_desc = D3D11_BUFFER_DESC {
            ByteWidth: u32::try_from(std::mem::size_of_val(mesh.vertices.as_slice()))
                .map_err(|_| "Too many vertices for a D3D buffer.")?,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            ..Default::default()
        };
        let vb_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: mesh.vertices.as_ptr() as *const _,
            ..Default::default()
        };
        let mut vb = None;
        device
            .CreateBuffer(&vb_desc, Some(&vb_data), Some(&mut vb))
            .map_err(|e| e.message())?;
        let vb = vb.ok_or("vb None")?;

        let ib_desc = D3D11_BUFFER_DESC {
            ByteWidth: u32::try_from(std::mem::size_of_val(mesh.indices.as_slice()))
                .map_err(|_| "Too many indices for a D3D buffer.")?,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
            ..Default::default()
        };
        let ib_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: mesh.indices.as_ptr() as *const _,
            ..Default::default()
        };
        let mut ib = None;
        device
            .CreateBuffer(&ib_desc, Some(&ib_data), Some(&mut ib))
            .map_err(|e| e.message())?;
        let ib = ib.ok_or("ib None")?;

        let cb = create_constant_buffer(device, std::mem::size_of::<ModelConstants>() as u32)?;

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_D24_UNORM_S8_UINT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DEPTH_STENCIL.0 as u32,
            ..Default::default()
        };
        let mut depth_tex = None;
        device
            .CreateTexture2D(&tex_desc, None, Some(&mut depth_tex))
            .map_err(|e| e.message())?;
        let depth_tex = depth_tex.ok_or("depth_tex None")?;
        let mut dsv = None;
        device
            .CreateDepthStencilView(&depth_tex, None, Some(&mut dsv))
            .map_err(|e| e.message())?;
        let dsv = dsv.ok_or("dsv None")?;

        let rast_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let mut raster = None;
        device
            .CreateRasterizerState(&rast_desc, Some(&mut raster))
            .map_err(|e| e.message())?;
        let raster = raster.ok_or("raster None")?;

        let dss_desc = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D11_COMPARISON_LESS,
            ..Default::default()
        };
        let mut dss = None;
        device
            .CreateDepthStencilState(&dss_desc, Some(&mut dss))
            .map_err(|e| e.message())?;
        let dss = dss.ok_or("dss None")?;

        Ok(ModelPipeline {
            vs,
            ps,
            input_layout,
            vb,
            ib,
            index_count: u32::try_from(mesh.indices.len())
                .map_err(|_| "Too many model indices.")?,
            cb,
            dsv,
            _depth_tex: depth_tex,
            raster,
            dss,
        })
    }
}

fn compute_render_size(
    width_px: u32,
    height_px: u32,
    quality: BgQuality,
    is_soft: bool,
) -> (u32, u32, u32) {
    let (ratio, max_w, max_h, fps) = quality.shader_scale_cap(is_soft);
    let mut rw = (width_px as f32 * ratio).round() as u32;
    let mut rh = (height_px as f32 * ratio).round() as u32;
    if rw > max_w {
        let s = max_w as f32 / rw as f32;
        rw = max_w;
        rh = (rh as f32 * s).round() as u32;
    }
    if rh > max_h {
        let s = max_h as f32 / rh as f32;
        rh = max_h;
        rw = (rw as f32 * s).round() as u32;
    }
    // Keep even dimensions for clean GPU alignment.
    rw = (rw.max(320) + 1) & !1;
    rh = (rh.max(180) + 1) & !1;
    (rw, rh, fps)
}

enum Backend {
    GlassBackdrop(ContainerVisual),
    Image {
        layer: Layer,
    },
    Video {
        session: VideoSession,
        visual: SpriteVisual,
    },
    Shader(ThreadedShader),
}

pub struct BackgroundEngine {
    gfx: Rc<Gfx>,
    pub root: ContainerVisual,
    scrim: SpriteVisual,
    backend: Option<Backend>,
    pub width_px: u32,
    pub height_px: u32,
    pub scale: f32,
    pub accent_color: Option<Color>,
    fixed_canvas: Option<Color>,
    pub last_error: Option<String>,
    dim_factor: f32,
    parallax: bool,
    visible: bool,
}

impl BackgroundEngine {
    pub fn new(
        gfx: &Rc<Gfx>,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let root = c.CreateContainerVisual()?;
        root.SetSize(Vector2 {
            X: width_px as f32,
            Y: height_px as f32,
        })?;
        let scrim = c.CreateSpriteVisual()?;
        scrim.SetSize(Vector2 {
            X: width_px as f32,
            Y: height_px as f32,
        })?;
        scrim.SetBrush(&c.CreateColorBrushWithColor(ui_color(Color::BLACK.alpha(0.22)))?)?;
        root.Children()?.InsertAtTop(&scrim)?;

        Ok(Self {
            gfx: gfx.clone(),
            root,
            scrim,
            backend: None,
            width_px,
            height_px,
            scale,
            accent_color: None,
            fixed_canvas: None,
            last_error: None,
            dim_factor: 1.0,
            parallax: true,
            visible: false,
        })
    }

    pub fn resize(
        &mut self,
        width_px: u32,
        height_px: u32,
        scale: f32,
        cfg: &BackgroundConfig,
        quality: BgQuality,
        appearance: crate::appearance::Appearance,
    ) {
        self.width_px = width_px;
        self.height_px = height_px;
        self.scale = scale;
        let _ = self.root.SetSize(Vector2 {
            X: width_px as f32,
            Y: height_px as f32,
        });
        let _ = self.scrim.SetSize(Vector2 {
            X: width_px as f32,
            Y: height_px as f32,
        });
        self.apply(cfg, quality, appearance);
    }

    pub fn apply(
        &mut self,
        cfg: &BackgroundConfig,
        quality: BgQuality,
        appearance: crate::appearance::Appearance,
    ) {
        self.parallax = cfg.parallax && !appearance.reduced;
        self.clear_backend();
        self.last_error = None;
        self.accent_color = None;
        let dark = appearance.dark;
        self.fixed_canvas = appearance.fixed_canvas(&cfg.active);
        if self.fixed_canvas.is_some() {
            self.set_dim(0.);
            return;
        }
        self.dim_factor = match cfg.active {
            BackgroundKind::FrostedGlass => 0.35,
            _ => 1.0,
        };
        self.set_dim(cfg.dim_opacity);

        let res = match &cfg.active {
            BackgroundKind::FrostedGlass => self.install_glass_backdrop(true, dark),
            BackgroundKind::LiveDesktopBlur => self.install_glass_backdrop(false, dark),
            BackgroundKind::BuiltinShader(preset) => self.install_preset(*preset, quality),
            BackgroundKind::CustomImage { path, .. } => self.install_image(path),
            BackgroundKind::CustomVideo { path, muted, .. } => self.install_video(path, *muted),
            BackgroundKind::CustomShader { path, .. } => self.install_custom_shader(path, quality),
            BackgroundKind::CustomModel3D { path, .. } => self.install_model3d(path, quality),
        };

        if let Err(err) = res {
            self.last_error = Some(err);
            let _ = self.install_preset(BuiltinPreset::AuroraSilk, quality);
        }

        // AutoPlay is disabled. Do not start the decoder when paused.
        if self.visible {
            if let Some(Backend::Video { session, .. }) = &self.backend {
                session.set_visible(true);
            }
        }
        self.recover_failed_video(quality);
    }

    /// Called from the UI thread after installation and on the existing
    /// maintenance timer. An asynchronous error changes only the live scene.
    pub fn recover_failed_video(&mut self, quality: BgQuality) -> bool {
        if !matches!(&self.backend, Some(Backend::Video { session, .. }) if session.failed()) {
            return false;
        }
        self.clear_backend();
        let mut reason =
            "Video playback failed. Check the file and codec or select another background."
                .to_owned();
        if let Err(error) = self.install_preset(BuiltinPreset::AuroraSilk, quality) {
            reason.push_str(&format!(
                "\nCould not start the fallback background ({error})."
            ));
        }
        self.last_error = Some(reason);
        true
    }

    pub fn set_dim(&self, dim: f32) {
        let a = (dim * self.dim_factor).clamp(0.0, 0.78);
        if let Ok(b) = self.gfx.compositor.CreateColorBrushWithColor(ui_color(
            self.fixed_canvas.unwrap_or_else(|| Color::BLACK.alpha(a)),
        )) {
            let _ = self.scrim.SetBrush(&b);
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        match &self.backend {
            Some(Backend::Video { session, .. }) => session.set_visible(visible),
            Some(Backend::Shader(s)) => s.shared.set_visible(visible),
            _ => {}
        }
    }

    /// Lock-free cursor parallax update (never blocks or triggers D2D repaints).
    pub fn set_mouse_norm(&self, mx: f32, my: f32) {
        match &self.backend {
            Some(Backend::Shader(s)) => {
                s.shared.mouse_xy.store(pack_xy(mx, my), Ordering::Release);
            }
            Some(Backend::Image { layer }) if self.parallax => {
                let dx = (0.5 - mx) * 24.0 * self.scale;
                let dy = (0.5 - my) * 16.0 * self.scale;
                let _ = layer.visual.SetOffset(Vector3 {
                    X: dx - 16.0 * self.scale,
                    Y: dy - 12.0 * self.scale,
                    Z: 0.0,
                });
            }
            _ => {}
        }
    }

    fn clear_backend(&mut self) {
        if let Some(old) = self.backend.take() {
            if let Ok(kids) = self.root.Children() {
                match old {
                    Backend::GlassBackdrop(v) => {
                        let _ = kids.Remove(&v);
                    }
                    Backend::Image { layer } => {
                        let _ = kids.Remove(&layer.visual);
                    }
                    Backend::Video { visual, .. } => {
                        let _ = kids.Remove(&visual);
                    }
                    Backend::Shader(s) => {
                        let _ = kids.Remove(&s.visual);
                    }
                }
            }
        }
    }

    fn insert_bottom(&self, v: &Visual) -> Result<(), String> {
        self.root
            .Children()
            .and_then(|kids| kids.InsertAtBottom(v))
            .map_err(|e| e.message())
    }

    /// Uses the proven `fursonek/smooth` `HostBackdropBrush + Effect::saturation` pipeline
    /// (DWM already blurs the desktop behind the window natively — chaining GaussianBlur on
    /// HostBackdropBrush fails/drops transparency on Windows 11).
    fn install_glass_backdrop(&mut self, airy_glass: bool, dark: bool) -> Result<(), String> {
        let c = &self.gfx.compositor;
        let container = c.CreateContainerVisual().map_err(|e| e.message())?;
        let size = Vector2 {
            X: self.width_px as f32,
            Y: self.height_px as f32,
        };
        container.SetSize(size).map_err(|e| e.message())?;

        let blur_sprite = c.CreateSpriteVisual().map_err(|e| e.message())?;
        blur_sprite.SetSize(size).map_err(|e| e.message())?;

        let use_live = transparency_enabled();
        let brush = if use_live {
            c.CreateHostBackdropBrush().ok().and_then(|behind| {
                let src = CompositionEffectSourceParameter::Create(h!("behind")).ok()?;
                let sat_val = if airy_glass { 1.32 } else { 1.55 };
                let sat = Effect::saturation(src.cast::<IGraphicsEffectSource>().ok()?, sat_val);
                let b = c.CreateEffectFactory(&sat).ok()?.CreateBrush().ok()?;
                b.SetSourceParameter(h!("behind"), &behind).ok()?;
                b.cast::<CompositionBrush>().ok()
            })
        } else {
            None
        };

        if let Some(b) = brush {
            blur_sprite.SetBrush(&b).map_err(|e| e.message())?;
        } else {
            let fallback = if dark {
                Color::from_hsl(225.0, 0.25, 0.12).alpha(0.92)
            } else {
                Color::from_hsl(220.0, 0.20, 0.92).alpha(0.92)
            };
            let b = c
                .CreateColorBrushWithColor(ui_color(fallback))
                .map_err(|e| e.message())?;
            blur_sprite.SetBrush(&b).map_err(|e| e.message())?;
        }
        container
            .Children()
            .and_then(|k| k.InsertAtTop(&blur_sprite))
            .map_err(|e| e.message())?;

        // Luminous glass sheen veil so Transparent Glass reads as real crystal frosted glass.
        let veil = c.CreateSpriteVisual().map_err(|e| e.message())?;
        veil.SetSize(size).map_err(|e| e.message())?;
        let grad = c.CreateLinearGradientBrush().map_err(|e| e.message())?;
        let _ = grad.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 });
        let _ = grad.SetEndPoint(Vector2 { X: 1.0, Y: 1.0 });
        let (top_col, bot_col) = if airy_glass {
            if dark {
                (
                    Color::WHITE.alpha(0.14),
                    Color::from_hsl(212.0, 0.65, 0.85).alpha(0.06),
                )
            } else {
                (
                    Color::WHITE.alpha(0.38),
                    Color::from_hsl(212.0, 0.55, 0.94).alpha(0.22),
                )
            }
        } else if dark {
            (
                Color::from_hsl(225.0, 0.30, 0.09).alpha(0.42),
                Color::from_hsl(232.0, 0.28, 0.06).alpha(0.52),
            )
        } else {
            (
                Color::from_hsl(215.0, 0.35, 0.96).alpha(0.46),
                Color::from_hsl(220.0, 0.30, 0.92).alpha(0.56),
            )
        };
        if let Ok(stops) = grad.ColorStops() {
            if let Ok(s0) = c.CreateColorGradientStopWithOffsetAndColor(0.0, ui_color(top_col)) {
                let _ = stops.Append(&s0);
            }
            if let Ok(s1) = c.CreateColorGradientStopWithOffsetAndColor(1.0, ui_color(bot_col)) {
                let _ = stops.Append(&s1);
            }
        }
        veil.SetBrush(&grad).map_err(|e| e.message())?;
        container
            .Children()
            .and_then(|k| k.InsertAtTop(&veil))
            .map_err(|e| e.message())?;

        self.insert_bottom(&container.cast().map_err(|e| e.message())?)?;
        self.accent_color = Some(Color::from_hsl(210.0, 0.78, 0.64));
        self.backend = Some(Backend::GlassBackdrop(container));
        Ok(())
    }

    fn install_preset(&mut self, preset: BuiltinPreset, quality: BgQuality) -> Result<(), String> {
        let ps = match preset {
            BuiltinPreset::AuroraSilk => shaders::AURORA_PS,
            BuiltinPreset::LiquidNebula => shaders::NEBULA_PS,
            BuiltinPreset::CyberGrid3D => shaders::CYBER_GRID_PS,
            BuiltinPreset::CrystalWarp3D => shaders::CRYSTAL_WARP_PS,
        };
        let (rw, rh, fps) =
            compute_render_size(self.width_px, self.height_px, quality, preset.is_soft());
        let (core, visual) =
            GpuCore::create(&self.gfx, self.width_px, self.height_px, rw, rh, ps, None)?;
        self.insert_bottom(&visual.cast().map_err(|e| e.message())?)?;
        self.accent_color = Some(match preset {
            BuiltinPreset::AuroraSilk => Color::from_hsl(165.0, 0.78, 0.62),
            BuiltinPreset::LiquidNebula => Color::from_hsl(285.0, 0.72, 0.68),
            BuiltinPreset::CyberGrid3D => Color::from_hsl(190.0, 0.85, 0.62),
            BuiltinPreset::CrystalWarp3D => Color::from_hsl(215.0, 0.82, 0.66),
        });
        let runner = ThreadedShader::start(core, visual, self.visible, self.parallax, fps);
        self.backend = Some(Backend::Shader(runner));
        Ok(())
    }

    fn install_image(&mut self, path: &str) -> Result<(), String> {
        let px =
            load_image_wic(path, 2560).ok_or_else(|| format!("Failed to load image: {path}"))?;
        let mut rgba = Vec::with_capacity((px.w.min(64) * px.h.min(64) * 4) as usize);
        let step_x = (px.w / 48).max(1) as usize;
        let step_y = (px.h / 48).max(1) as usize;
        for y in (0..px.h as usize).step_by(step_y) {
            for x in (0..px.w as usize).step_by(step_x) {
                let i = (y * px.w as usize + x) * 4;
                rgba.extend_from_slice(&[
                    px.bgra[i + 2],
                    px.bgra[i + 1],
                    px.bgra[i],
                    px.bgra[i + 3],
                ]);
            }
        }
        self.accent_color = extract_accent(&rgba);

        let bmp = Bitmap::new(px.w, px.h, px.bgra);
        let layer = self.gfx.layer().map_err(|e| e.message())?;
        let dw = self.width_px as f32 / self.scale + 32.0;
        let dh = self.height_px as f32 / self.scale + 24.0;
        layer
            .paint(dw, dh, self.scale, |p| p.image(&bmp, p.area(), 0.0, 1.0))
            .map_err(|e| e.message())?;
        layer
            .visual
            .SetOffset(Vector3 {
                X: -16.0 * self.scale,
                Y: -12.0 * self.scale,
                Z: 0.0,
            })
            .map_err(|e| e.message())?;
        self.insert_bottom(&layer.visual.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::Image { layer });
        Ok(())
    }

    fn install_video(&mut self, path: &str, muted: bool) -> Result<(), String> {
        if !std::path::Path::new(path).is_file() {
            return Err(format!("Video file not found: {path}"));
        }
        let (session, comp_surface) = VideoSession::open(
            path,
            muted,
            Size {
                Width: self.width_px as f32,
                Height: self.height_px as f32,
            },
            &self.gfx.compositor,
        )
        .map_err(|e| e.message())?;
        let brush = self
            .gfx
            .compositor
            .CreateSurfaceBrushWithSurface(&comp_surface)
            .map_err(|e| e.message())?;
        brush
            .SetStretch(CompositionStretch::UniformToFill)
            .map_err(|e| e.message())?;
        let visual = self
            .gfx
            .compositor
            .CreateSpriteVisual()
            .map_err(|e| e.message())?;
        visual.SetBrush(&brush).map_err(|e| e.message())?;
        visual
            .SetSize(Vector2 {
                X: self.width_px as f32,
                Y: self.height_px as f32,
            })
            .map_err(|e| e.message())?;
        self.insert_bottom(&visual.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::Video { session, visual });
        Ok(())
    }

    fn install_custom_shader(&mut self, path: &str, quality: BgQuality) -> Result<(), String> {
        let source = read_background_text(path.as_ref(), CustomBgType::Shader)
            .map_err(|e| format!("Failed to read shader '{path}': {e}"))?;
        let (rw, rh, fps) = compute_render_size(self.width_px, self.height_px, quality, false);
        let (core, visual) = GpuCore::create(
            &self.gfx,
            self.width_px,
            self.height_px,
            rw,
            rh,
            &source,
            None,
        )?;
        self.insert_bottom(&visual.cast().map_err(|e| e.message())?)?;
        let runner = ThreadedShader::start(core, visual, self.visible, self.parallax, fps);
        self.backend = Some(Backend::Shader(runner));
        Ok(())
    }

    fn install_model3d(&mut self, path: &str, quality: BgQuality) -> Result<(), String> {
        let text = read_background_text(path.as_ref(), CustomBgType::Model3D)
            .map_err(|e| format!("Failed to read 3D OBJ '{path}': {e}"))?;
        let mesh = Mesh::parse(&text)?;
        let (rw, rh, fps) = compute_render_size(self.width_px, self.height_px, quality, false);
        let (core, visual) = GpuCore::create(
            &self.gfx,
            self.width_px,
            self.height_px,
            rw,
            rh,
            shaders::MODEL3D_BACKDROP_PS,
            Some(&mesh),
        )?;
        self.insert_bottom(&visual.cast().map_err(|e| e.message())?)?;
        let runner = ThreadedShader::start(core, visual, self.visible, self.parallax, fps);
        self.backend = Some(Backend::Shader(runner));
        Ok(())
    }
}

fn mat4_mul(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
    let mut o = [0.0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = a[r * 4] * b[c]
                + a[r * 4 + 1] * b[4 + c]
                + a[r * 4 + 2] * b[8 + c]
                + a[r * 4 + 3] * b[12 + c];
        }
    }
    o
}

fn mat4_rot_y(rad: f32) -> [f32; 16] {
    let (s, c) = rad.sin_cos();
    [
        c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_rot_x(rad: f32) -> [f32; 16] {
    let (s, c) = rad.sin_cos();
    [
        1.0, 0.0, 0.0, 0.0, 0.0, c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let norm = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

    let z = norm(sub(eye, target));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    [
        x[0],
        y[0],
        z[0],
        0.0,
        x[1],
        y[1],
        z[1],
        0.0,
        x[2],
        y[2],
        z[2],
        0.0,
        -dot(x, eye),
        -dot(y, eye),
        -dot(z, eye),
        1.0,
    ]
}

fn mat4_perspective(fov_y: f32, aspect: f32, znear: f32, zfar: f32) -> [f32; 16] {
    let f = 1.0 / (fov_y * 0.5).tan();
    [
        f / aspect.max(0.1),
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        zfar / (znear - zfar),
        -1.0,
        0.0,
        0.0,
        (znear * zfar) / (znear - zfar),
        0.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn paused_render_worker_can_resume_or_stop_without_a_frame() {
        for resume in [false, true] {
            let shared = RenderShared::new(false, true, 60);
            let worker = shared.clone();
            let (ready, started) = mpsc::channel();
            let (send, result) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                ready.send(()).unwrap();
                send.send(worker.wait_until_active()).unwrap();
            });
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            shared.set_visible(false);
            assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
            if resume {
                shared.set_visible(true);
                shared.set_visible(true);
            } else {
                shared.signal_stop();
            }
            assert_eq!(result.recv_timeout(Duration::from_secs(5)).unwrap(), resume);
            thread.join().unwrap();
        }
    }

    #[test]
    fn stop_wins_even_if_a_late_resume_arrives() {
        let shared = RenderShared::new(true, false, 30);
        shared.set_visible(false);
        shared.signal_stop();
        shared.set_visible(true);
        assert!(!shared.wait_until_active());
    }
}
