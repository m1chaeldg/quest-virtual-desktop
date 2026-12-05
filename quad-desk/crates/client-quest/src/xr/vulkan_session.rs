//! Minimal Headless Vulkan 1.1 + OpenXR Session Bootstrap (`XR_KHR_vulkan_enable2`).
//!
//! Creates a bare Vulkan device & graphics queue solely to satisfy `xrCreateSession` with
//! `XrGraphicsBindingVulkan2KHR` — ZERO shaders, ZERO render passes, ZERO scene draw calls!
//! All visual pixels are delivered directly by `XR_FB_passthrough` (Layer 0) and
//! `AMediaCodec` → `XR_KHR_android_surface_swapchain` (Layers 1..N).

use std::ffi::{c_void, CString};

use ash::vk::{self, Handle};
use openxr as xr;
use openxr::sys as xr_sys;
use tracing::{info, warn};

use crate::error::ClientError;
use crate::xr::QuestXrInstance;

/// Tracks OpenXR session lifecycle state transitions driven by `xrPollEvent`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SessionEventOutcome {
    /// Continue running; `session_running` indicates whether `xrWaitFrame`/`xrEndFrame` should tick.
    Continue { session_running: bool },
    /// Runtime requested exit (`EXITING` / `LOSS_PENDING`).
    ExitRequested,
}

/// Owns the minimal headless Vulkan 1.1 device, OpenXR `XrSession`, and `LOCAL` reference space.
pub struct QuestVulkanSession {
    _vk_entry: ash::Entry,
    vk_instance: ash::Instance,
    vk_device: ash::Device,
    instance_fp: xr::raw::Instance,
    xr_instance_raw: xr_sys::Instance,
    session: xr_sys::Session,
    local_space: xr_sys::Space,
    session_running: bool,
}

impl QuestVulkanSession {
    /// Bootstraps a headless Vulkan 1.1 device via `XR_KHR_vulkan_enable2`, creates the OpenXR
    /// `XrSession`, and allocates a `LOCAL` reference space centered at the user's seated head pose.
    pub fn create(xr_inst: &QuestXrInstance) -> Result<Self, ClientError> {
        let vk_entry = unsafe {
            ash::Entry::load()
                .map_err(|e| ClientError::Android(format!("ash::Entry::load (libvulkan.so): {e}")))?
        };
        let raw_instance = xr_inst.instance().as_raw();
        let system = xr_inst.system();
        let fp = *xr_inst.instance().fp();
        let vk2_fp = unsafe { xr::raw::VulkanEnable2KHR::load(xr_inst.entry(), raw_instance)? };

        // 1. Query required Vulkan API version (mandatory before xrCreateVulkanInstanceKHR)
        let mut reqs = xr_sys::GraphicsRequirementsVulkanKHR::out(core::ptr::null_mut());
        let req_res = unsafe {
            (vk2_fp.get_vulkan_graphics_requirements2)(raw_instance, system, reqs.as_mut_ptr())
        };
        if req_res.into_raw() < 0 {
            return Err(ClientError::OpenXr(req_res));
        }

        // 2. Create Vulkan 1.1 Instance via xrCreateVulkanInstanceKHR
        let app_name = CString::new("QuadDesk").unwrap();
        let engine_name = CString::new("QuadDeskZeroCopy").unwrap();
        let vk_app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .application_version(1)
            .engine_name(&engine_name)
            .engine_version(1)
            .api_version(vk::API_VERSION_1_1);
        let vk_inst_ci = vk::InstanceCreateInfo::default().application_info(&vk_app_info);

        let get_vk_proc: xr_sys::pfn::VoidFunction = unsafe {
            core::mem::transmute(vk_entry.static_fn().get_instance_proc_addr)
        };
        let xr_vk_inst_ci = xr_sys::VulkanInstanceCreateInfoKHR {
            ty: xr_sys::VulkanInstanceCreateInfoKHR::TYPE,
            next: core::ptr::null(),
            system_id: system,
            create_flags: xr_sys::VulkanInstanceCreateFlagsKHR::EMPTY,
            pfn_get_instance_proc_addr: Some(get_vk_proc),
            vulkan_create_info: (&vk_inst_ci as *const vk::InstanceCreateInfo).cast(),
            vulkan_allocator: core::ptr::null(),
        };

        let mut raw_vk_instance: *const c_void = core::ptr::null();
        let mut vk_result: i32 = 0;
        let inst_res = unsafe {
            (vk2_fp.create_vulkan_instance)(
                raw_instance,
                &xr_vk_inst_ci,
                &mut raw_vk_instance,
                &mut vk_result,
            )
        };
        if inst_res.into_raw() < 0 || vk_result != 0 || raw_vk_instance.is_null() {
            return Err(ClientError::Android(format!(
                "xrCreateVulkanInstanceKHR failed (xr={inst_res:?}, vk={vk_result})"
            )));
        }

        let vk_instance_handle = vk::Instance::from_raw(raw_vk_instance as usize as u64);
        let vk_instance = unsafe { ash::Instance::load(vk_entry.static_fn(), vk_instance_handle) };

        // 3. Query physical device via xrGetVulkanGraphicsDevice2KHR
        let get_dev_info = xr_sys::VulkanGraphicsDeviceGetInfoKHR {
            ty: xr_sys::VulkanGraphicsDeviceGetInfoKHR::TYPE,
            next: core::ptr::null(),
            system_id: system,
            vulkan_instance: raw_vk_instance,
        };
        let mut raw_vk_phys: *const c_void = core::ptr::null();
        let phys_res = unsafe {
            (vk2_fp.get_vulkan_graphics_device2)(raw_instance, &get_dev_info, &mut raw_vk_phys)
        };
        if phys_res.into_raw() < 0 || raw_vk_phys.is_null() {
            unsafe { vk_instance.destroy_instance(None) };
            return Err(ClientError::OpenXr(phys_res));
        }
        let vk_phys = vk::PhysicalDevice::from_raw(raw_vk_phys as usize as u64);

        // 4. Pick graphics queue family and create headless VkDevice via xrCreateVulkanDeviceKHR
        let queue_props = unsafe { vk_instance.get_physical_device_queue_family_properties(vk_phys) };
        let queue_family_index = queue_props
            .iter()
            .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .unwrap_or(0) as u32;

        let priorities = [1.0f32];
        let queue_ci = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family_index)
            .queue_priorities(&priorities)];
        let dev_ci = vk::DeviceCreateInfo::default().queue_create_infos(&queue_ci);

        let xr_vk_dev_ci = xr_sys::VulkanDeviceCreateInfoKHR {
            ty: xr_sys::VulkanDeviceCreateInfoKHR::TYPE,
            next: core::ptr::null(),
            system_id: system,
            create_flags: xr_sys::VulkanDeviceCreateFlagsKHR::EMPTY,
            pfn_get_instance_proc_addr: Some(get_vk_proc),
            vulkan_physical_device: raw_vk_phys,
            vulkan_create_info: (&dev_ci as *const vk::DeviceCreateInfo).cast(),
            vulkan_allocator: core::ptr::null(),
        };

        let mut raw_vk_device: *const c_void = core::ptr::null();
        let mut vk_dev_res: i32 = 0;
        let dev_res = unsafe {
            (vk2_fp.create_vulkan_device)(
                raw_instance,
                &xr_vk_dev_ci,
                &mut raw_vk_device,
                &mut vk_dev_res,
            )
        };
        if dev_res.into_raw() < 0 || vk_dev_res != 0 || raw_vk_device.is_null() {
            unsafe { vk_instance.destroy_instance(None) };
            return Err(ClientError::Android(format!(
                "xrCreateVulkanDeviceKHR failed (xr={dev_res:?}, vk={vk_dev_res})"
            )));
        }

        let vk_device_handle = vk::Device::from_raw(raw_vk_device as usize as u64);
        let vk_device = unsafe { ash::Device::load(vk_instance.fp_v1_0(), vk_device_handle) };

        // 5. Create OpenXR Session bound to the headless Vulkan2 device
        let binding = xr_sys::GraphicsBindingVulkanKHR {
            ty: xr_sys::GraphicsBindingVulkanKHR::TYPE,
            next: core::ptr::null(),
            instance: raw_vk_instance,
            physical_device: raw_vk_phys,
            device: raw_vk_device,
            queue_family_index,
            queue_index: 0,
        };
        let session_ci = xr_sys::SessionCreateInfo {
            ty: xr_sys::SessionCreateInfo::TYPE,
            next: (&binding as *const xr_sys::GraphicsBindingVulkanKHR).cast(),
            create_flags: xr_sys::SessionCreateFlags::EMPTY,
            system_id: system,
        };
        let mut session = xr_sys::Session::NULL;
        let sess_res = unsafe { (fp.create_session)(raw_instance, &session_ci, &mut session) };
        if sess_res.into_raw() < 0 || session == xr_sys::Session::NULL {
            unsafe {
                vk_device.destroy_device(None);
                vk_instance.destroy_instance(None);
            }
            return Err(ClientError::OpenXr(sess_res));
        }

        // 6. Create LOCAL reference space centered at seated head origin
        let space_ci = xr_sys::ReferenceSpaceCreateInfo {
            ty: xr_sys::ReferenceSpaceCreateInfo::TYPE,
            next: core::ptr::null(),
            reference_space_type: xr_sys::ReferenceSpaceType::LOCAL,
            pose_in_reference_space: xr_sys::Posef::IDENTITY,
        };
        let mut local_space = xr_sys::Space::NULL;
        let space_res =
            unsafe { (fp.create_reference_space)(session, &space_ci, &mut local_space) };
        if space_res.into_raw() < 0 {
            unsafe {
                let _ = (fp.destroy_session)(session);
                vk_device.destroy_device(None);
                vk_instance.destroy_instance(None);
            }
            return Err(ClientError::OpenXr(space_res));
        }

        info!(
            queue_family_index,
            "Headless Vulkan2 OpenXR Session & LOCAL reference space created (zero scene shaders)"
        );

        Ok(Self {
            _vk_entry: vk_entry,
            vk_instance,
            vk_device,
            instance_fp: fp,
            xr_instance_raw: raw_instance,
            session,
            local_space,
            session_running: false,
        })
    }

    pub fn raw_session(&self) -> xr_sys::Session {
        self.session
    }

    pub fn local_space(&self) -> xr_sys::Space {
        self.local_space
    }

    pub fn is_running(&self) -> bool {
        self.session_running
    }

    /// Pumps `xrPollEvent` and handles OpenXR session transitions (`READY → xrBeginSession`,
    /// `STOPPING → xrEndSession`, `EXITING` / `LOSS_PENDING`).
    pub fn poll_events(&mut self) -> Result<SessionEventOutcome, ClientError> {
        loop {
            let mut buffer = xr_sys::EventDataBuffer {
                ty: xr_sys::EventDataBuffer::TYPE,
                next: core::ptr::null(),
                varying: [0; 4000],
            };
            let res = unsafe { (self.instance_fp.poll_event)(self.xr_instance_raw, &mut buffer) };
            if res == xr_sys::Result::EVENT_UNAVAILABLE {
                break;
            }
            if res.into_raw() < 0 {
                return Err(ClientError::OpenXr(res));
            }

            if buffer.ty == xr_sys::EventDataSessionStateChanged::TYPE {
                let ev = unsafe {
                    &*((&buffer as *const xr_sys::EventDataBuffer)
                        .cast::<xr_sys::EventDataSessionStateChanged>())
                };
                match ev.state {
                    xr_sys::SessionState::READY => {
                        let begin_info = xr_sys::SessionBeginInfo {
                            ty: xr_sys::SessionBeginInfo::TYPE,
                            next: core::ptr::null(),
                            primary_view_configuration_type:
                                xr_sys::ViewConfigurationType::PRIMARY_STEREO,
                        };
                        let r = unsafe { (self.instance_fp.begin_session)(self.session, &begin_info) };
                        if r.into_raw() < 0 {
                            return Err(ClientError::OpenXr(r));
                        }
                        self.session_running = true;
                        info!("OpenXR Session READY -> xrBeginSession(PRIMARY_STEREO)");
                    }
                    xr_sys::SessionState::STOPPING => {
                        let _ = unsafe { (self.instance_fp.end_session)(self.session) };
                        self.session_running = false;
                        info!("OpenXR Session STOPPING -> xrEndSession");
                    }
                    xr_sys::SessionState::EXITING | xr_sys::SessionState::LOSS_PENDING => {
                        warn!(state = ?ev.state, "OpenXR Session exiting");
                        self.session_running = false;
                        return Ok(SessionEventOutcome::ExitRequested);
                    }
                    _ => {}
                }
            }
        }

        Ok(SessionEventOutcome::Continue {
            session_running: self.session_running,
        })
    }
}

impl Drop for QuestVulkanSession {
    fn drop(&mut self) {
        unsafe {
            if self.session_running {
                let _ = (self.instance_fp.end_session)(self.session);
                self.session_running = false;
            }
            if self.local_space != xr_sys::Space::NULL {
                let _ = (self.instance_fp.destroy_space)(self.local_space);
                self.local_space = xr_sys::Space::NULL;
            }
            if self.session != xr_sys::Session::NULL {
                let _ = (self.instance_fp.destroy_session)(self.session);
                self.session = xr_sys::Session::NULL;
            }
            self.vk_device.destroy_device(None);
            self.vk_instance.destroy_instance(None);
        }
    }
}
