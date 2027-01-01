//! The VM runs in a separate executable invocation. Its entire host interface
//! consists of bounded JSON requests on private pipes. Rust validates each one.
use super::*;
use std::io::{BufRead, Write};
pub(super) const LIMIT: u64 = 512 * 1024;

fn message() -> Result<V> {
    let mut buf = String::new();
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_line(&mut buf)?;
    ensure!(buf.len() <= LIMIT as usize, "Oversized message");
    Ok(serde_json::from_str(&buf)?)
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn restrict() -> Result<()> {
    use libc::*;
    // The child has one thread, no inherited secrets and no JS bindings to OS APIs.
    // Filter after loading the binary, before evaluating any supplied code.
    let op = |code, k, jt, jf| sock_filter { code, k, jt, jf };
    let arch = if cfg!(target_arch = "x86_64") {
        0xc000003e
    } else {
        0xc00000b7
    };
    let mut code = vec![
        op(0x20, 4, 0, 0),
        op(0x15, arch, 1, 0),
        op(0x06, SECCOMP_RET_KILL_PROCESS, 0, 0),
        op(0x20, 0, 0, 0),
    ];
    for n in [
        SYS_read,
        SYS_write,
        SYS_exit,
        SYS_exit_group,
        SYS_close,
        SYS_futex,
        SYS_clock_gettime,
        SYS_mmap,
        SYS_mprotect,
        SYS_munmap,
        SYS_mremap,
        SYS_brk,
        SYS_madvise,
        SYS_rt_sigreturn,
        SYS_rt_sigprocmask,
        SYS_sigaltstack,
        SYS_getrandom,
    ] {
        code.push(op(0x15, n as u32, 0, 1));
        code.push(op(0x06, SECCOMP_RET_ALLOW, 0, 0));
    }
    code.push(op(0x06, SECCOMP_RET_ERRNO | EPERM as u32, 0, 0));
    let program = sock_fprog {
        len: code.len() as u16,
        filter: code.as_mut_ptr(),
    };
    // SAFETY: the kernel copies the BPF program before prctl returns. The
    // program and backing buffer remain live and unmodified throughout.
    unsafe {
        ensure!(
            syscall(SYS_close_range, 3u32, u32::MAX, 0u32) == 0,
            "Cannot close inherited descriptors"
        );
        ensure!(
            setrlimit(
                RLIMIT_CPU,
                &rlimit {
                    rlim_cur: 4,
                    rlim_max: 5
                }
            ) == 0,
            "CPU limit"
        );
        ensure!(
            setrlimit(
                RLIMIT_AS,
                &rlimit {
                    rlim_cur: 192 << 20,
                    rlim_max: 192 << 20
                }
            ) == 0,
            "Memory limit"
        );
        ensure!(
            prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
                && prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program) == 0,
            "Cannot isolate VM"
        );
    }
    Ok(())
}
/// Parse with the exact same constructor and process limits as a run.
/// There is no provider or host exchange installed in check mode.
pub(super) fn check(root: &Path, source: &str) -> Result<()> {
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir_in(root)?;
    let mut child = Command::new(host::current_exe()?)
        .arg("workflow-vm")
        .current_dir(dir.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"source":source,"check":true})
    );
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Cannot check JavaScript on this host"
    );
    sent?;
    let reply: V = serde_json::from_slice(&output.stdout)?;
    if let Some(error) = reply["error"].as_str() {
        bail!("JavaScript syntax: {error}")
    }
    ensure!(reply["valid"] == true, "Unexpected syntax check result");
    Ok(())
}
pub(crate) fn child() -> Result<()> {
    let input = message()?;
    let source = input["source"].as_str().context("Missing source")?;
    let runtime = rquickjs::Runtime::new()?;
    runtime.set_memory_limit(24 << 20);
    runtime.set_max_stack_size(512 << 10);
    let context = rquickjs::Context::full(&runtime)?;
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    restrict()?;
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    ensure!(
        super::definitions::bundled_source(source),
        "Dynamic workflows unavailable here"
    );
    let checking = input["check"] == true;
    let answer = context.with(|ctx| -> rquickjs::Result<String> {
        // Pass source as a string. Constructing the function parses its body
        // without running any part of it, including top-level statements.
        ctx.globals().set("body", source)?;
        ctx.eval::<(), _>(
            r#"
            const program = new Function("ctx", '"use strict";\n' + body);
        "#,
        )?;
        if checking {
            return Ok(String::new());
        }

        let call = rquickjs::Function::new(
            ctx.clone(),
            |message_text: String| -> rquickjs::Result<String> {
                if message_text.len() > LIMIT as usize || message_text.contains('\n') {
                    return Err(rquickjs::Error::WouldBlock);
                }
                println!("{message_text}");
                std::io::stdout()
                    .flush()
                    .map_err(|_| rquickjs::Error::WouldBlock)?;
                message()
                    .map(|v| v.to_string())
                    .map_err(|_| rquickjs::Error::WouldBlock)
            },
        )?;
        if input["strategy"] != true {
            ctx.globals().set("exchange", call)?;
        }
        ctx.globals().set("strategyEnabled", input["strategy"] == true)?;
        ctx.globals().set("input", input["input"].to_string())?;
        ctx.globals().set("overlapEnabled", input["overlap"] == true)?;
        ctx.globals().set("investigationEnabled", input["investigation"] == true)?;
        ctx.eval::<String, _>(
            r#"
            "use strict";
            const send = x => JSON.parse(exchange(JSON.stringify(x)));
            const ctx = Object.freeze({
              input: JSON.parse(input),
              decision: decision => send({decision}),
              artifact: (name,value) => send({artifact:name,value}),
              ...(investigationEnabled ? {
                budget: (lens, options={}) => send({budget:{lens,options}}),
                evidence: (view="record") => send({evidence:view}),
                observe: (requests, options={}) => send({observe:{requests,options}}),
                agents: (lens,tasks,data={},options={}) => send({agents:{lens,tasks,data,options}})
              } : {
                parallel: jobs => send({jobs}),
                agent(role,task,data) {
                  const [out]=send({jobs:[{role,task,data}]});
                  if (!out) throw Error("Worker failed");
                  return out;
                }
              }),
              ...(overlapEnabled ? {
                overlap: (primary, side, dependencies) => send({overlap: dependencies ? {jobs:[primary,side], dependencies} : [primary,side]}),
                join: () => send({join:true})
              } : {}),
              phase: name => send({phase:name})
            });
            const result = program(strategyEnabled ? Object.freeze({input:ctx.input}) : ctx);
            if (result != null && typeof result.then === "function")
              throw Error("Promises are unsupported. Use synchronous ctx.agent or ctx.parallel and return a JSON value.");
            const encoded = JSON.stringify(result);
            if (encoded === undefined)
              throw Error("Return a JSON value from the program.");
            encoded
        "#,
        )
    });
    let answer = match answer {
        Ok(_) if checking => {
            println!("{}", json!({"valid":true}));
            return Ok(());
        }
        Ok(answer) => answer,
        Err(err) => {
            // Report only a short program diagnostic. The stack and input
            // belong to the worker process and never become progress text.
            let message = context.with(|ctx| {
                let fallback = || err.to_string();
                let text = ctx
                    .catch()
                    .as_exception()
                    .and_then(|e| e.message())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(fallback);
                text.chars()
                    .take(240)
                    .filter(|c| !c.is_control())
                    .collect::<String>()
            });
            println!("{}", json!({"error":message}));
            return Ok(());
        }
    };

    ensure!(answer.len() < LIMIT as usize, "Oversized report");
    println!("{}", json!({"done":serde_json::from_str::<V>(&answer)?}));
    Ok(())
}
