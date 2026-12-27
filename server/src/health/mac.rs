use super::*;
use std::mem::{size_of, zeroed};
use std::sync::OnceLock;

// The host send right is retained once for the lifetime of this server.
static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();

pub fn read(s: &mut Sample) -> Counters {
    s.mac = true;
    let mut cpu = None;
    // SAFETY: each output is a zero-initialized C value matching the selector.
    // Mach sizes are in integer_t units, sysctl lengths are bytes.
    unsafe {
        // libc marks the binding deprecated, but the underlying Mach API is supported.
        #[allow(deprecated)]
        let host = *HOST.get_or_init(|| libc::mach_host_self());
        let mut load: libc::host_cpu_load_info = zeroed();
        let mut n = libc::HOST_CPU_LOAD_INFO_COUNT;
        if libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut load).cast(),
            &mut n,
        ) == 0
        {
            let total = load.cpu_ticks.iter().map(|v| *v as u64).sum::<u64>();
            cpu = Some((
                total - load.cpu_ticks[libc::CPU_STATE_IDLE as usize] as u64,
                total,
            ));
        }
        let mut vm: libc::vm_statistics64 = zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let page = libc::sysconf(libc::_SC_PAGESIZE);
        if page > 0
            && libc::host_statistics64(host, libc::HOST_VM_INFO64, (&raw mut vm).cast(), &mut count)
                == 0
        {
            s.values[MEMORY] = Some(mib(
                (vm.free_count as u64 + vm.inactive_count as u64) * page as u64
            ));
        }
        let mut total = 0u64;
        if libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut total).cast(),
            &mut size_of::<u64>(),
            std::ptr::null_mut(),
            0,
        ) == 0
        {
            s.memory = Some(mib(total));
        }
        let mut swap: libc::xsw_usage = zeroed();
        if libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            (&raw mut swap).cast(),
            &mut size_of::<libc::xsw_usage>(),
            std::ptr::null_mut(),
            0,
        ) == 0
        {
            s.values[SWAP] = Some(mib(swap.xsu_used));
        }
        let mut boot: libc::timeval = zeroed();
        if libc::sysctlbyname(
            c"kern.boottime".as_ptr(),
            (&raw mut boot).cast(),
            &mut size_of::<libc::timeval>(),
            std::ptr::null_mut(),
            0,
        ) == 0
        {
            s.uptime = u64::try_from(s.at - boot.tv_sec).ok();
        }
        let mut avg = 0.;
        if libc::getloadavg(&mut avg, 1) == 1 {
            s.values[LOAD] = Some((avg * 100.) as u32);
        }
    }
    Counters {
        cpu,
        ..Default::default()
    }
}
pub fn processes() -> Scan {
    let mut scan = Scan::default();
    let mut pids = [0i32; 8192];
    // SAFETY: buffers are sized in bytes for libproc. Check returned length
    // before accessing a task. Short names are bounded rather than C strings.
    unsafe {
        let uid = libc::geteuid();
        let count = libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            std::mem::size_of_val(&pids) as i32,
        );
        scan.partial = count <= 0 || count >= pids.len() as i32;
        for &pid in pids.iter().take(count.max(0) as usize) {
            let mut info: libc::proc_taskallinfo = zeroed();
            let len = size_of::<libc::proc_taskallinfo>() as i32;
            if libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKALLINFO,
                0,
                (&raw mut info).cast(),
                len,
            ) != len
            {
                scan.partial = true;
                continue;
            }
            let b = info.pbsd;
            if b.pbi_uid != uid {
                continue;
            }
            let t = info.ptinfo;
            let name = b
                .pbi_comm
                .iter()
                .take_while(|v| **v != 0)
                .map(|v| *v as u8)
                .collect::<Vec<_>>();
            let id = (
                pid as u32,
                b.pbi_start_tvsec * 1_000_000 + b.pbi_start_tvusec,
            );
            scan.rows.push((
                id,
                String::from_utf8_lossy(&name).into_owned(),
                (t.pti_total_user + t.pti_total_system) / 1000,
                mib(t.pti_resident_size),
            ));
        }
    }
    scan
}
