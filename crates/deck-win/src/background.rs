use crate::apps::load_image_wic;
use crate::shaders;
use crate::win_util::{file_uri, transparency_enabled};
use deck_core::model::{BackgroundConfig, BackgroundKind, BuiltinPreset};
use deck_core::obj::{Mesh, Vertex3D};
use smooth_compose::effect::Effect;
use smooth_compose::glass::ui_color;
use smooth_compose::{Bitmap, Gfx, Layer};
use smooth_shapes::color::{accent as extract_accent, Color};
use std::ffi::c_void;
use std::rc::Rc;
use windows::core::{h, s, w, Interface, HSTRING, PCSTR};
use windows::Foundation::{Size, Uri};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlayer, MediaPlayerSurface};
use windows::UI::Composition::{
    CompositionEffectSourceParameter, CompositionStretch, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::WinRT::Composition::ICompositorInterop;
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
                let s = String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).to_string();
                s.trim().to_string()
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

struct GpuRenderer {
    _device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    rtv: ID3D11RenderTargetView,
    bg_vs: ID3D11VertexShader,
    bg_ps: ID3D11PixelShader,
    frame_cb: ID3D11Buffer,
    model: Option<ModelPipeline>,
    visual: SpriteVisual,
    width: u32,
    height: u32,
    time: f32,
}

impl GpuRenderer {
    fn create(
        gfx: &Rc<Gfx>,
        width: u32,
        height: u32,
        ps_source: &str,
        mesh: Option<&Mesh>,
    ) -> Result<Self, String> {
        let w = width.max(2);
        let h = height.max(2);

        let (device, ctx) = create_d3d_device()?;
        let dxgi_dev: IDXGIDevice = device.cast().map_err(|e| e.message())?;
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory1().map_err(|e| e.message())? };

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swap_chain = unsafe {
            factory
                .CreateSwapChainForComposition(&dxgi_dev, &sc_desc, None)
                .map_err(|e| format!("CreateSwapChainForComposition failed: {}", e.message()))?
        };

        let back_buf: ID3D11Texture2D = unsafe {
            swap_chain
                .GetBuffer(0)
                .map_err(|e| e.message())?
        };
        let mut rtv = None;
        unsafe {
            device
                .CreateRenderTargetView(&back_buf, None, Some(&mut rtv))
                .map_err(|e| e.message())?;
        }
        let rtv = rtv.ok_or_else(|| "RTV creation returned None".to_string())?;

        // Compile fullscreen VS & PS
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

        let frame_cb = create_constant_buffer(&device, std::mem::size_of::<FrameConstants>() as u32)?;

        let model = match mesh {
            Some(m) => Some(create_model_pipeline(&device, w, h, m)?),
            None => None,
        };

        // Bind swapchain to Windows Composition Surface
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
        let visual = gfx.compositor.CreateSpriteVisual().map_err(|e| e.message())?;
        visual.SetBrush(&brush).map_err(|e| e.message())?;
        visual
            .SetSize(Vector2 { X: w as f32, Y: h as f32 })
            .map_err(|e| e.message())?;

        Ok(Self {
            _device: device,
            ctx,
            swap_chain,
            rtv,
            bg_vs,
            bg_ps,
            frame_cb,
            model,
            visual,
            width: w,
            height: h,
            time: 0.0,
        })
    }

    fn render(&mut self, dt: f32, mouse: (f32, f32), page_offset: f32) {
        self.time += dt;
        let fc = FrameConstants {
            i_time: self.time,
            i_page: page_offset,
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
                self.ctx.ClearDepthStencilView(dsv, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            }

            // Fullscreen shader pass
            self.ctx.IASetInputLayout(None);
            self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.bg_vs, None);
            self.ctx.PSSetShader(&self.bg_ps, None);
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.frame_cb.clone())]));
            self.ctx.Draw(3, 0);

            // Optional 3D OBJ mesh pass
            if let Some(ref m) = self.model {
                let aspect = self.width as f32 / self.height.max(1) as f32;
                let angle_y = self.time * 0.48 + (mouse.0 - 0.5) * 2.4 + page_offset * 0.6;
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
                self.ctx
                    .IASetVertexBuffers(0, 1, Some(&Some(m.vb.clone())), Some(&stride), Some(&offset));
                self.ctx
                    .IASetIndexBuffer(&m.ib, DXGI_FORMAT_R32_UINT, 0);
                self.ctx.VSSetShader(&m.vs, None);
                self.ctx.VSSetConstantBuffers(0, Some(&[Some(m.cb.clone())]));
                self.ctx.PSSetShader(&m.ps, None);
                self.ctx.PSSetConstantBuffers(0, Some(&[Some(m.cb.clone())]));
                self.ctx.DrawIndexed(m.index_count, 0, 0);

                // Reset rasterizer state
                self.ctx.RSSetState(None);
                self.ctx.OMSetDepthStencilState(None, 0);
            }

            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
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
        if ctx.Map(cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok()
            && !mapped.pData.is_null()
        {
            std::ptr::copy_nonoverlapping(val as *const T as *const u8, mapped.pData as *mut u8, std::mem::size_of::<T>());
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
        device.CreateVertexShader(&vs_bytes, None, Some(&mut vs)).map_err(|e| e.message())?;
        device.CreatePixelShader(&ps_bytes, None, Some(&mut ps)).map_err(|e| e.message())?;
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
            ByteWidth: (mesh.vertices.len() * std::mem::size_of::<Vertex3D>()) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            ..Default::default()
        };
        let vb_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: mesh.vertices.as_ptr() as *const _,
            ..Default::default()
        };
        let mut vb = None;
        device.CreateBuffer(&vb_desc, Some(&vb_data), Some(&mut vb)).map_err(|e| e.message())?;
        let vb = vb.ok_or("vb None")?;

        let ib_desc = D3D11_BUFFER_DESC {
            ByteWidth: (mesh.indices.len() * std::mem::size_of::<u32>()) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
            ..Default::default()
        };
        let ib_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: mesh.indices.as_ptr() as *const _,
            ..Default::default()
        };
        let mut ib = None;
        device.CreateBuffer(&ib_desc, Some(&ib_data), Some(&mut ib)).map_err(|e| e.message())?;
        let ib = ib.ok_or("ib None")?;

        let cb = create_constant_buffer(device, std::mem::size_of::<ModelConstants>() as u32)?;

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_D24_UNORM_S8_UINT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DEPTH_STENCIL.0 as u32,
            ..Default::default()
        };
        let mut depth_tex = None;
        device.CreateTexture2D(&tex_desc, None, Some(&mut depth_tex)).map_err(|e| e.message())?;
        let depth_tex = depth_tex.ok_or("depth_tex None")?;
        let mut dsv = None;
        device.CreateDepthStencilView(&depth_tex, None, Some(&mut dsv)).map_err(|e| e.message())?;
        let dsv = dsv.ok_or("dsv None")?;

        let rast_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let mut raster = None;
        device.CreateRasterizerState(&rast_desc, Some(&mut raster)).map_err(|e| e.message())?;
        let raster = raster.ok_or("raster None")?;

        let dss_desc = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D11_COMPARISON_LESS,
            ..Default::default()
        };
        let mut dss = None;
        device.CreateDepthStencilState(&dss_desc, Some(&mut dss)).map_err(|e| e.message())?;
        let dss = dss.ok_or("dss None")?;

        Ok(ModelPipeline {
            vs,
            ps,
            input_layout,
            vb,
            ib,
            index_count: mesh.indices.len() as u32,
            cb,
            dsv,
            _depth_tex: depth_tex,
            raster,
            dss,
        })
    }
}

enum Backend {
    LiveBlur(SpriteVisual),
    Image { layer: Layer },
    Video { player: MediaPlayer, _surface: MediaPlayerSurface, visual: SpriteVisual },
    Shader(GpuRenderer),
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
    pub last_error: Option<String>,
    parallax: bool,
    visible: bool,
}

impl BackgroundEngine {
    pub fn new(gfx: &Rc<Gfx>, width_px: u32, height_px: u32, scale: f32) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let root = c.CreateContainerVisual()?;
        root.SetSize(Vector2 { X: width_px as f32, Y: height_px as f32 })?;
        let scrim = c.CreateSpriteVisual()?;
        scrim.SetSize(Vector2 { X: width_px as f32, Y: height_px as f32 })?;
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
            last_error: None,
            parallax: true,
            visible: false,
        })
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32, scale: f32, cfg: &BackgroundConfig) {
        self.width_px = width_px;
        self.height_px = height_px;
        self.scale = scale;
        let _ = self.root.SetSize(Vector2 { X: width_px as f32, Y: height_px as f32 });
        let _ = self.scrim.SetSize(Vector2 { X: width_px as f32, Y: height_px as f32 });
        self.apply(cfg);
    }

    pub fn apply(&mut self, cfg: &BackgroundConfig) {
        self.parallax = cfg.parallax;
        self.set_dim(cfg.dim_opacity);
        self.clear_backend();
        self.last_error = None;
        self.accent_color = None;

        let res = match &cfg.active {
            BackgroundKind::LiveDesktopBlur => self.install_live_blur(),
            BackgroundKind::BuiltinShader(preset) => self.install_preset(*preset),
            BackgroundKind::CustomImage { path, .. } => self.install_image(path),
            BackgroundKind::CustomVideo { path, muted, .. } => self.install_video(path, *muted),
            BackgroundKind::CustomShader { path, .. } => self.install_custom_shader(path),
            BackgroundKind::CustomModel3D { path, .. } => self.install_model3d(path),
        };

        if let Err(err) = res {
            self.last_error = Some(err);
            let _ = self.install_preset(BuiltinPreset::AuroraSilk);
        }

        if let Some(Backend::Video { ref player, .. }) = self.backend {
            if self.visible {
                let _ = player.Play();
            } else {
                let _ = player.Pause();
            }
        }
    }

    pub fn set_dim(&self, dim: f32) {
        if let Ok(b) = self
            .gfx
            .compositor
            .CreateColorBrushWithColor(ui_color(Color::BLACK.alpha(dim.clamp(0.0, 0.78))))
        {
            let _ = self.scrim.SetBrush(&b);
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        if let Some(Backend::Video { ref player, .. }) = self.backend {
            if visible {
                let _ = player.Play();
            } else {
                let _ = player.Pause();
            }
        }
    }

    pub fn is_animated(&self) -> bool {
        matches!(self.backend, Some(Backend::Shader(_)))
    }

    pub fn tick(&mut self, dt: f32, mouse_norm: (f32, f32), page_offset: f32) {
        if !self.visible {
            return;
        }
        let m = if self.parallax { mouse_norm } else { (0.5, 0.5) };
        let po = if self.parallax { page_offset } else { 0.0 };
        match &mut self.backend {
            Some(Backend::Shader(r)) => r.render(dt.clamp(0.0, 0.1), m, po),
            Some(Backend::Image { layer }) => {
                if self.parallax {
                    let dx = (0.5 - m.0) * 24.0 * self.scale;
                    let dy = (0.5 - m.1) * 16.0 * self.scale;
                    let _ = layer.visual.SetOffset(Vector3 { X: dx - 16.0 * self.scale, Y: dy - 12.0 * self.scale, Z: 0.0 });
                } else {
                    let _ = layer.visual.SetOffset(Vector3 { X: -16.0 * self.scale, Y: -12.0 * self.scale, Z: 0.0 });
                }
            }
            _ => {}
        }
    }

    fn clear_backend(&mut self) {
        if let Some(old) = self.backend.take() {
            if let Ok(kids) = self.root.Children() {
                match old {
                    Backend::LiveBlur(v) => { let _ = kids.Remove(&v); }
                    Backend::Image { layer } => { let _ = kids.Remove(&layer.visual); }
                    Backend::Video { player, visual, .. } => {
                        let _ = player.Pause();
                        let _ = kids.Remove(&visual);
                    }
                    Backend::Shader(r) => { let _ = kids.Remove(&r.visual); }
                }
            }
        }
    }

    fn insert_bottom(&self, v: &windows::UI::Composition::Visual) -> Result<(), String> {
        self.root
            .Children()
            .and_then(|kids| kids.InsertAtBottom(v))
            .map_err(|e| e.message())
    }

    fn install_live_blur(&mut self) -> Result<(), String> {
        let c = &self.gfx.compositor;
        let v = c.CreateSpriteVisual().map_err(|e| e.message())?;
        v.SetSize(Vector2 { X: self.width_px as f32, Y: self.height_px as f32 })
            .map_err(|e| e.message())?;
        let use_live = transparency_enabled();
        let brush = if use_live {
            c.CreateHostBackdropBrush().ok().and_then(|behind| {
                let src = CompositionEffectSourceParameter::Create(h!("behind")).ok()?;
                let blur = Effect::blur(src.cast::<IGraphicsEffectSource>().ok()?, 28.0);
                let sat = Effect::saturation(blur.cast::<IGraphicsEffectSource>().ok()?, 1.45);
                let b = c.CreateEffectFactory(&sat).ok()?.CreateBrush().ok()?;
                b.SetSourceParameter(h!("behind"), &behind).ok()?;
                b.cast::<windows::UI::Composition::CompositionBrush>().ok()
            })
        } else {
            None
        };
        if let Some(b) = brush {
            v.SetBrush(&b).map_err(|e| e.message())?;
        } else {
            let b = c
                .CreateColorBrushWithColor(ui_color(Color::from_hsl(225.0, 0.25, 0.12).alpha(0.92)))
                .map_err(|e| e.message())?;
            v.SetBrush(&b).map_err(|e| e.message())?;
        }
        self.insert_bottom(&v.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::LiveBlur(v));
        Ok(())
    }

    fn install_preset(&mut self, preset: BuiltinPreset) -> Result<(), String> {
        let ps = match preset {
            BuiltinPreset::AuroraSilk => shaders::AURORA_PS,
            BuiltinPreset::LiquidNebula => shaders::NEBULA_PS,
            BuiltinPreset::CyberGrid3D => shaders::CYBER_GRID_PS,
            BuiltinPreset::CrystalWarp3D => shaders::CRYSTAL_WARP_PS,
        };
        let mut r = GpuRenderer::create(&self.gfx, self.width_px, self.height_px, ps, None)?;
        r.render(0.0, (0.5, 0.5), 0.0);
        self.insert_bottom(&r.visual.cast().map_err(|e| e.message())?)?;
        self.accent_color = Some(match preset {
            BuiltinPreset::AuroraSilk => Color::from_hsl(165.0, 0.78, 0.62),
            BuiltinPreset::LiquidNebula => Color::from_hsl(285.0, 0.72, 0.68),
            BuiltinPreset::CyberGrid3D => Color::from_hsl(190.0, 0.85, 0.62),
            BuiltinPreset::CrystalWarp3D => Color::from_hsl(215.0, 0.82, 0.66),
        });
        self.backend = Some(Backend::Shader(r));
        Ok(())
    }

    fn install_image(&mut self, path: &str) -> Result<(), String> {
        let px = load_image_wic(path, 2560)
            .ok_or_else(|| format!("Failed to load image: {path}"))?;
        // Extract dominant color accent on a cheap sample.
        let mut rgba = Vec::with_capacity((px.w.min(64) * px.h.min(64) * 4) as usize);
        let step_x = (px.w / 48).max(1) as usize;
        let step_y = (px.h / 48).max(1) as usize;
        for y in (0..px.h as usize).step_by(step_y) {
            for x in (0..px.w as usize).step_by(step_x) {
                let i = (y * px.w as usize + x) * 4;
                rgba.extend_from_slice(&[px.bgra[i + 2], px.bgra[i + 1], px.bgra[i], px.bgra[i + 3]]);
            }
        }
        self.accent_color = extract_accent(&rgba);

        let bmp = Bitmap::new(px.w, px.h, px.bgra);
        let layer = self.gfx.layer().map_err(|e| e.message())?;
        // Oversize slightly for smooth mouse parallax without showing edges.
        let dw = self.width_px as f32 / self.scale + 32.0;
        let dh = self.height_px as f32 / self.scale + 24.0;
        layer
            .paint(dw, dh, self.scale, |p| p.image(&bmp, p.area(), 0.0, 1.0))
            .map_err(|e| e.message())?;
        layer
            .visual
            .SetOffset(Vector3 { X: -16.0 * self.scale, Y: -12.0 * self.scale, Z: 0.0 })
            .map_err(|e| e.message())?;
        self.insert_bottom(&layer.visual.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::Image { layer });
        Ok(())
    }

    fn install_video(&mut self, path: &str, muted: bool) -> Result<(), String> {
        if !std::path::Path::new(path).is_file() {
            return Err(format!("Video file not found: {path}"));
        }
        let uri = Uri::CreateUri(&HSTRING::from(file_uri(path))).map_err(|e| e.message())?;
        let source = MediaSource::CreateFromUri(&uri).map_err(|e| e.message())?;
        let player = MediaPlayer::new().map_err(|e| e.message())?;
        player.SetIsLoopingEnabled(true).map_err(|e| e.message())?;
        player.SetIsMuted(muted).map_err(|e| e.message())?;
        player.SetSource(&source).map_err(|e| e.message())?;
        player
            .SetSurfaceSize(Size { Width: self.width_px as f32, Height: self.height_px as f32 })
            .map_err(|e| e.message())?;
        let surface = player.GetSurface(&self.gfx.compositor).map_err(|e| e.message())?;
        let comp_surface = surface.CompositionSurface().map_err(|e| e.message())?;
        let brush = self
            .gfx
            .compositor
            .CreateSurfaceBrushWithSurface(&comp_surface)
            .map_err(|e| e.message())?;
        brush
            .SetStretch(CompositionStretch::UniformToFill)
            .map_err(|e| e.message())?;
        let visual = self.gfx.compositor.CreateSpriteVisual().map_err(|e| e.message())?;
        visual.SetBrush(&brush).map_err(|e| e.message())?;
        visual
            .SetSize(Vector2 { X: self.width_px as f32, Y: self.height_px as f32 })
            .map_err(|e| e.message())?;
        self.insert_bottom(&visual.cast().map_err(|e| e.message())?)?;
        if self.visible {
            let _ = player.Play();
        }
        self.backend = Some(Backend::Video { player, _surface: surface, visual });
        Ok(())
    }

    fn install_custom_shader(&mut self, path: &str) -> Result<(), String> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read shader '{path}': {e}"))?;
        let mut r = GpuRenderer::create(&self.gfx, self.width_px, self.height_px, &source, None)?;
        r.render(0.0, (0.5, 0.5), 0.0);
        self.insert_bottom(&r.visual.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::Shader(r));
        Ok(())
    }

    fn install_model3d(&mut self, path: &str) -> Result<(), String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read 3D OBJ '{path}': {e}"))?;
        let mesh = Mesh::parse(&text)?;
        let mut r = GpuRenderer::create(
            &self.gfx,
            self.width_px,
            self.height_px,
            shaders::MODEL3D_BACKDROP_PS,
            Some(&mesh),
        )?;
        r.render(0.0, (0.5, 0.5), 0.0);
        self.insert_bottom(&r.visual.cast().map_err(|e| e.message())?)?;
        self.backend = Some(Backend::Shader(r));
        Ok(())
    }
}

// Minimal row-major 4x4 matrix math for the 3D OBJ viewer (no external crate needed).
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
        c, 0.0, -s, 0.0,
        0.0, 1.0, 0.0, 0.0,
        s, 0.0, c, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_rot_x(rad: f32) -> [f32; 16] {
    let (s, c) = rad.sin_cos();
    [
        1.0, 0.0, 0.0, 0.0,
        0.0, c, s, 0.0,
        0.0, -s, c, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let norm = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

    let z = norm(sub(eye, target));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    [
        x[0], y[0], z[0], 0.0,
        x[1], y[1], z[1], 0.0,
        x[2], y[2], z[2], 0.0,
        -dot(x, eye), -dot(y, eye), -dot(z, eye), 1.0,
    ]
}

fn mat4_perspective(fov_y: f32, aspect: f32, znear: f32, zfar: f32) -> [f32; 16] {
    let f = 1.0 / (fov_y * 0.5).tan();
    [
        f / aspect.max(0.1), 0.0, 0.0, 0.0,
        0.0, f, 0.0, 0.0,
        0.0, 0.0, zfar / (znear - zfar), -1.0,
        0.0, 0.0, (znear * zfar) / (znear - zfar), 0.0,
    ]
}
