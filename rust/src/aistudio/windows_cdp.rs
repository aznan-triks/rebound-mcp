use super::*;

/// Builds the Windows UI Automation script that clicks "Allow" / "Autoriser"
/// ONLY on Chromium/Brave's remote-debugging confirmation modal ("Allow remote debugging?"),
/// identified by its unique "Turn off in settings" / "Desactiver dans les parametres" button
/// or dialog title inside a Chromium/Brave browser window.
/// Skips `ControlType.Document` (web DOM) and Chrome's `ConfirmInfoBarWithNormalLabel` /
/// `InfoBarContainerView` (which also displays a "Turn off in settings" button) so the scan
/// finishes in ~200ms and never gets trapped on the automation infobar.
/// Chromium ignores UIA `Invoke()` on unfocused security dialogs and during its initial
/// input-protection window, so this script focuses the Allow button, restores the user's
/// previous foreground window right after clicking, and retries until the dialog disappears.
/// Process-wide lock serializing prompted CDP handshakes + Windows UIA modal approval
/// so connecting two browsers simultaneously never races `SetForegroundWindow` or UIA focus.
pub(crate) fn cdp_approval_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[allow(dead_code)]
pub fn build_windows_cdp_approver_script(browser_hint: &str) -> String {
    build_windows_cdp_approver_script_for_pid(browser_hint, None)
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn build_windows_cdp_approver_script_for_pid(browser_hint: &str, target_pid: Option<u32>) -> String {
    let fam = normalize_browser_family(browser_hint);
    let proc_filter = match fam.as_str() {
        "chrome" | "chrome-beta" | "chrome-canary" | "chromium" => "^chrome$",
        "brave" => "^brave$",
        "edge" | "edge-beta" => "^msedge$",
        "vivaldi" => "^vivaldi$",
        _ => "^(chrome|brave|msedge|vivaldi|chromium)$",
    };
    let pid_val = target_pid.unwrap_or(0);
    format!(
        concat!(
            "$ErrorActionPreference='SilentlyContinue';",
            "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
            "$e=[char]0x00E9;$eg=[char]0x00E8;$a=[char]0x00E0;$o=[char]0x00F3;",
            "$reProc='{proc_filter}';",
            "$targetPid=[int]{pid_val};",
            "$reOff=\"Turn off in settings|Open settings|Ouvrir les param${{eg}}tres|D${{e}}sactiver dans les param${{eg}}tres|D${{e}}sactiver dans les r${{e}}glages|In den Einstellungen deaktivieren|Desactivar en la configuraci${{o}}n|Disattiva nelle impostazioni\";",
            "$reTitle=\"Allow remote debugging|Allow debugging|remote debugging|Autoriser le d${{e}}bogage|D${{e}}bogage ${{a}} distance|D${{e}}bogage distant|Remote-Debugging|Permitir depuraci${{o}}n remota|Consentire il debug remoto\";",
            "$reAllow='^(Allow|Allow once|Autoriser|Autoriser une fois|Zulassen|Permitir|Consenti)$';",
            "$reSkipCls='^(ConfirmInfoBarWithNormalLabel|InfoBarContainerView)$';",
            "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "$docType=[System.Windows.Automation.ControlType]::Document;",
            "$btnType=[System.Windows.Automation.ControlType]::Button;",
            "$walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;",
            "$procCache=@{{}};",
            // A window that closes meanwhile makes these calls throw: that is the end of its list, not of the script.
            "function First-Node($n){{try{{return $walker.GetFirstChild($n)}}catch{{return $null}}}};",
            "function Next-Node($n){{try{{return $walker.GetNextSibling($n)}}catch{{return $null}}}};",
            "$deadline=[DateTime]::UtcNow.AddSeconds(20);",
            "$lastWins=0;$attempts=0;$scanPass=0;$lastPn='';$lastBtn='';$script:prevFg=[IntPtr]::Zero;$script:restoredHwnd=[IntPtr]::Zero;$script:wasIconic=$false;$script:win32Ready=$false;",
            "function Ensure-Win32(){{",
            "  if($script:win32Ready){{return}};",
            "  try{{Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public static class ReboundCdpWin32{{[DllImport(\"user32.dll\")]public static extern IntPtr GetForegroundWindow();[DllImport(\"user32.dll\")]public static extern bool SetForegroundWindow(IntPtr h);[DllImport(\"user32.dll\")]public static extern bool BringWindowToTop(IntPtr h);[DllImport(\"user32.dll\")]public static extern bool ShowWindow(IntPtr h,int n);[DllImport(\"user32.dll\")]public static extern bool IsIconic(IntPtr h);[DllImport(\"user32.dll\")]public static extern void SwitchToThisWindow(IntPtr h,bool fAltTab);[DllImport(\"user32.dll\")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);[DllImport(\"user32.dll\")]public static extern bool AttachThreadInput(uint idAttach,uint idAttachTo,bool fAttach);[DllImport(\"kernel32.dll\")]public static extern uint GetCurrentThreadId();[DllImport(\"user32.dll\")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);[DllImport(\"user32.dll\")]public static extern bool ScreenToClient(IntPtr h,ref POINT p);[StructLayout(LayoutKind.Sequential)]public struct POINT{{public int X;public int Y;}}[StructLayout(LayoutKind.Sequential)]public struct LII{{public uint s;public uint t;}}[DllImport(\"user32.dll\")]static extern bool GetLastInputInfo(ref LII i);public static uint IdleMs(){{var i=new LII();i.s=8;GetLastInputInfo(ref i);return unchecked((uint)Environment.TickCount-i.t);}}}}'}}catch{{}};",
            "  $script:win32Ready=$true;",
            "}}",
            "function User-AtRest(){{Ensure-Win32; try{{return ([ReboundCdpWin32]::IdleMs() -ge 1500)}}catch{{return $true}}}}",
            "function Get-ModalHwnd($el,[IntPtr]$fallbackHwnd){{",
            "  $cur=$el;",
            "  for($k=0;$k -lt 14;$k++){{",
            "    if($cur -eq $null -or $cur -eq $root){{break}};",
            "    try{{$h=[IntPtr]$cur.Current.NativeWindowHandle; if($h -ne [IntPtr]::Zero){{return $h}}}}catch{{}};",
            "    $cur=$walker.GetParent($cur);",
            "  }}",
            "  return $fallbackHwnd;",
            "}}",
            "function PostClick-Button($btn,[IntPtr]$targetHwnd){{",
            "  if($targetHwnd -eq [IntPtr]::Zero){{return}};",
            "  Ensure-Win32;",
            "  try{{",
            "    $r=$btn.Current.BoundingRectangle;",
            "    if($r.Width -le 0 -or $r.Height -le 0){{return}};",
            "    $pt=New-Object ReboundCdpWin32+POINT;",
            "    $pt.X=[int]($r.X+($r.Width/2));$pt.Y=[int]($r.Y+($r.Height/2));",
            "    if([ReboundCdpWin32]::ScreenToClient($targetHwnd,[ref]$pt)){{",
            "      $lp=[IntPtr](($pt.Y -shl 16) -bor ($pt.X -band 0xFFFF));",
            "      [void][ReboundCdpWin32]::PostMessage($targetHwnd,0x0201,[IntPtr]1,$lp);",
            "      Start-Sleep -Milliseconds 30;",
            "      [void][ReboundCdpWin32]::PostMessage($targetHwnd,0x0202,[IntPtr]0,$lp);",
            "    }}",
            "  }}catch{{}};",
            "}}",
            "function Focus-CdpWindow([IntPtr]$dlgHwnd,[IntPtr]$parentHwnd){{",
            "  Ensure-Win32;",
            "  $target=if($dlgHwnd -ne [IntPtr]::Zero){{$dlgHwnd}}else{{$parentHwnd}};",
            "  if($target -eq [IntPtr]::Zero){{return}};",
            "  try{{",
            "    if($parentHwnd -ne [IntPtr]::Zero -and [ReboundCdpWin32]::IsIconic($parentHwnd)){{if($script:restoredHwnd -eq [IntPtr]::Zero){{$script:restoredHwnd=$parentHwnd;$script:wasIconic=$true}}; [void][ReboundCdpWin32]::ShowWindow($parentHwnd,9); Start-Sleep -Milliseconds 140;}};",
            "    $fg=[ReboundCdpWin32]::GetForegroundWindow();",
            "    if($fg -ne $target){{",
            "      $curTid=[ReboundCdpWin32]::GetCurrentThreadId();",
            "      [uint32]$p1=0;[uint32]$p2=0;",
            "      $fgTid=if($fg -ne [IntPtr]::Zero){{[ReboundCdpWin32]::GetWindowThreadProcessId($fg,[ref]$p1)}}else{{0}};",
            "      $tgTid=[ReboundCdpWin32]::GetWindowThreadProcessId($target,[ref]$p2);",
            "      $att1=$false;$att2=$false;",
            "      if($fgTid -ne 0 -and $fgTid -ne $curTid){{$att1=[ReboundCdpWin32]::AttachThreadInput($curTid,$fgTid,$true)}};",
            "      if($tgTid -ne 0 -and $tgTid -ne $curTid -and $tgTid -ne $fgTid){{$att2=[ReboundCdpWin32]::AttachThreadInput($curTid,$tgTid,$true)}};",
            "      try{{",
            "        [ReboundCdpWin32]::SwitchToThisWindow($target,$true);",
            "        [void][ReboundCdpWin32]::BringWindowToTop($target);",
            "        [void][ReboundCdpWin32]::SetForegroundWindow($target);",
            "      }}finally{{",
            "        if($att2){{[void][ReboundCdpWin32]::AttachThreadInput($curTid,$tgTid,$false)}};",
            "        if($att1){{[void][ReboundCdpWin32]::AttachThreadInput($curTid,$fgTid,$false)}};",
            "      }}",
            "    }}",
            "  }}catch{{}};",
            "}}",
            "function Restore-PrevWindow(){{",
            "  if(-not $script:win32Ready){{return}};",
            "  if($script:wasIconic -and $script:restoredHwnd -ne [IntPtr]::Zero){{try{{[void][ReboundCdpWin32]::ShowWindow($script:restoredHwnd,6)}}catch{{}}; $script:wasIconic=$false;}};",
            "  if($script:prevFg -ne [IntPtr]::Zero){{try{{[void][ReboundCdpWin32]::SetForegroundWindow($script:prevFg)}}catch{{}}; $script:prevFg=[IntPtr]::Zero;}};",
            "}}",
            "function Find-ButtonsFast($node){{",
            "  $res=New-Object System.Collections.ArrayList;",
            "  $st=New-Object System.Collections.Stack;",
            "  $st.Push(@($node,0));",
            "  while($st.Count -gt 0){{",
            "    $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "    if($d -gt 12){{continue}};",
            "    $ct=$el.Current.ControlType;",
            "    if($ct -eq $docType){{continue}};",
            "    $cls=$el.Current.ClassName;",
            "    if($cls -match $reSkipCls){{continue}};",
            "    if($ct -eq $btnType){{[void]$res.Add($el)}};",
            "    $ch=First-Node $el;",
            "    while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=Next-Node $ch}};",
            "  }}",
            "  return $res;",
            "}}",
            "try{{",
            "while([DateTime]::UtcNow -lt $deadline){{",
            "  try{{",
            "  $scanPass++;",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  $lastWins=0;$foundModal=$false;",
            "  foreach($w in $wins){{",
            "    $pid0=[int]$w.Current.ProcessId;",
            "    if($targetPid -gt 0 -and $pid0 -ne $targetPid){{continue}};",
            "    if(-not $procCache.ContainsKey($pid0)){{",
            "      try{{$procCache[$pid0]=(Get-Process -Id $pid0 -ErrorAction Stop).ProcessName}}catch{{$procCache[$pid0]=''}};",
            "    }}",
            "    $pn=$procCache[$pid0];",
            "    if($pn -notmatch $reProc){{continue}};",
            "    $lastWins++;",
            "    $wHwnd=[IntPtr]$w.Current.NativeWindowHandle;",
            "    $anchors=New-Object System.Collections.ArrayList;",
            "    if($w.Current.Name -match $reTitle){{[void]$anchors.Add($w)}};",
            "    if($anchors.Count -eq 0){{",
            "    $st=New-Object System.Collections.Stack;",
            "    $st.Push(@($w,0));",
            "    while($st.Count -gt 0){{",
            "      $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "      if($d -gt 14){{continue}};",
            "      $ct=$el.Current.ControlType;",
            "      if($ct -eq $docType){{continue}};",
            "      $cls=$el.Current.ClassName;",
            "      if($cls -match $reSkipCls){{continue}};",
            "      $nm=$el.Current.Name;",
            "      if(($nm -match $reTitle) -or (($ct -eq $btnType) -and ($nm -match $reOff))){{[void]$anchors.Add($el)}};",
            "      $ch=First-Node $el;",
            "      while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=Next-Node $ch}};",
            "    }}",
            "    }}",
            "    foreach($anchor in $anchors){{",
            "      $scope=$anchor;",
            "      for($lvl=0; $lvl -lt 7; $lvl++){{",
            "        if($lvl -gt 0){{",
            "          $p=$walker.GetParent($scope);",
            "          if($p -eq $null -or $p -eq $root){{break}};",
            "          $scope=$p;",
            "        }}",
            "        $cands=Find-ButtonsFast $scope;",
            "        foreach($cb in $cands){{",
            "          $bn=$cb.Current.Name;",
            "          if($bn -match $reAllow){{",
            "            $foundModal=$true;$lastPn=$pn;$lastBtn=$bn;",
            "            if(-not $cb.Current.IsEnabled){{break}};",
            "            $dlgHwnd=Get-ModalHwnd $cb $wHwnd;",
            "            $attempts++;",
            "            if($attempts -eq 1){{",
            "              if($w.Current.IsOffscreen -or $cb.Current.IsOffscreen){{",
            "                Ensure-Win32;",
            "                try{{if($script:prevFg -eq [IntPtr]::Zero){{$script:prevFg=[ReboundCdpWin32]::GetForegroundWindow()}}; if([ReboundCdpWin32]::IsIconic($wHwnd)){{$script:restoredHwnd=$wHwnd;$script:wasIconic=$true;[void][ReboundCdpWin32]::ShowWindow($wHwnd,9);}}}}catch{{}};",
            "                Start-Sleep -Milliseconds 650;",
            "              }}else{{",
            "                Start-Sleep -Milliseconds 560;",
            "              }}",
            "              $inv=$null;",
            "              if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{try{{$inv.Invoke()}}catch{{}}}};",
            "            }}elseif($attempts -eq 2 -or -not (User-AtRest)){{",
            "              PostClick-Button $cb $dlgHwnd;",
            "              $inv=$null;",
            "              if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{try{{$inv.Invoke()}}catch{{}}}};",
            "            }}else{{",
            "              Ensure-Win32;",
            "              if($script:prevFg -eq [IntPtr]::Zero){{try{{$script:prevFg=[ReboundCdpWin32]::GetForegroundWindow()}}catch{{}}}};",
            "              if(-not $cb.Current.HasKeyboardFocus){{Focus-CdpWindow $dlgHwnd $wHwnd; try{{$cb.SetFocus()}}catch{{}};}};",
            "              Start-Sleep -Milliseconds 600;",
            "              $inv=$null;",
            "              $didInv=$false;",
            "              if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{try{{$inv.Invoke();$didInv=$true}}catch{{}}}};",
            "              PostClick-Button $cb $dlgHwnd;",
            "              if(((-not $didInv) -or ($attempts -ge 4)) -and ($cb.Current.HasKeyboardFocus -or ([ReboundCdpWin32]::GetForegroundWindow() -eq $dlgHwnd))){{",
            "                try{{$cb.SetFocus(); Start-Sleep -Milliseconds 60; Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait(' ');}}catch{{}};",
            "              }}",
            "            }}",
            "            break;",
            "          }}",
            "        }}",
            "        if($foundModal -or $scope -eq $w){{break}};",
            "      }}",
            "      if($foundModal){{break}};",
            "    }}",
            "    if($foundModal){{break}};",
            "  }}",
            "  if($attempts -gt 0 -and -not $foundModal){{",
            "    Restore-PrevWindow;",
            "    Write-Output ('APPROVED:'+$lastPn+':'+$lastBtn+':tries='+$attempts); exit 0;",
            "  }}",
            "  }}catch{{}};",   // one look lost, the next one comes right after
            "  Start-Sleep -Milliseconds 180;",
            "}}",
            "Write-Output ('TIMEOUT:'+$lastWins+':tries='+$attempts);",
            "}}finally{{Restore-PrevWindow;}}"
        ),
        proc_filter = proc_filter,
        pid_val = pid_val
    )
}

#[cfg(target_os = "windows")]
pub(crate) struct CdpApproverGuard {
    child: Arc<Mutex<Option<std::process::Child>>>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

#[cfg(target_os = "windows")]
impl Drop for CdpApproverGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.child.lock() {
            if let Some(mut ch) = slot.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) struct CdpApproverGuard;

#[cfg(any(target_os = "windows", test))]
pub(super) fn windows_powershell_exe() -> String {
    let sys_root = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .unwrap_or_else(|_| r"C:\Windows".to_string());
    let root = sys_root.trim_end_matches(['\\', '/']);
    format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(target_os = "windows")]
pub(crate) fn spawn_cdp_prompt_auto_approver(browser_hint: &str, target_pid: Option<u32>) -> Option<CdpApproverGuard> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let hint_owned = browser_hint.to_string();
    let script = build_windows_cdp_approver_script_for_pid(browser_hint, target_pid);
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16);
    let mut spawned = match StdCommand::new(windows_powershell_exe())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Sta",
            "-EncodedCommand",
            &encoded,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            crate::debug_log::warn("aistudio.approver", format!("[{hint_owned}] spawn failed: {e}"));
            return None;
        }
    };
    let stdout = spawned.stdout.take();
    let stderr = spawned.stderr.take();
    let child_arc = Arc::new(Mutex::new(Some(spawned)));
    let child_for_wait = child_arc.clone();
    let handle = tokio::task::spawn_blocking(move || {
        let mut out_str = String::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_string(&mut out_str);
        }
        let mut err_str = String::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut err_str);
        }
        if let Ok(mut slot) = child_for_wait.lock() {
            if let Some(mut ch) = slot.take() {
                let _ = ch.wait();
            }
        }
        let txt = out_str.trim();
        let err_clean = err_str.trim();
        let has_real_err = !err_clean.is_empty() && !err_clean.starts_with("#< CLIXML");
        if !txt.is_empty() {
            if txt.starts_with("TIMEOUT:") {
                let detail = if has_real_err { format!("{txt} | stderr={err_clean}") } else { txt.to_string() };
                crate::debug_log::warn("aistudio.approver", format!("[{hint_owned}] {detail}"));
            } else {
                crate::debug_log::info("aistudio.approver", format!("[{hint_owned}] {txt}"));
            }
        } else if has_real_err {
            crate::debug_log::warn("aistudio.approver", format!("[{hint_owned}] stderr={err_clean}"));
        }
    });
    Some(CdpApproverGuard {
        child: child_arc,
        handle: Some(handle),
    })
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_cdp_prompt_auto_approver(_browser_hint: &str, _target_pid: Option<u32>) -> Option<CdpApproverGuard> {
    None
}

/// Builds the opt-in Windows UI Automation script that clicks ONLY the Close/Dismiss (`×`)
/// button on Chromium's remote-debugging / automated-control infobar (never clicks "Turn off
/// in settings", "Disable", "Settings", or "Cancel", and skips `ControlType.Document` so web
/// DOM controls are never touched). Descends through `InfoBarContainerView` /
/// `BraveInfoBarContainerView` to inspect each individual infobar separately so sibling bars
/// (e.g. `--no-sandbox`) are never mis-clicked. Runs silently in the background without stealing focus.
#[allow(dead_code)]
pub fn build_windows_hide_banner_script(browser_hint: &str) -> String {
    build_windows_hide_banner_script_for_pid(browser_hint, None)
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn build_windows_hide_banner_script_for_pid(browser_hint: &str, target_pid: Option<u32>) -> String {
    build_windows_hide_banner_script_with_timeout(browser_hint, target_pid, 7)
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn build_windows_hide_banner_script_with_timeout(
    browser_hint: &str,
    target_pid: Option<u32>,
    wait_secs: u64,
) -> String {
    let fam = normalize_browser_family(browser_hint);
    let proc_filter = match fam.as_str() {
        "chrome" | "chrome-beta" | "chrome-canary" | "chromium" => "^chrome$",
        "brave" => "^brave$",
        "edge" | "edge-beta" => "^msedge$",
        "vivaldi" => "^vivaldi$",
        _ => "^(chrome|brave|msedge|vivaldi|chromium)$",
    };
    let pid_val = target_pid.unwrap_or(0);
    let secs = wait_secs.clamp(1, 15);
    let single_pass_flag = if secs <= 1 { "$true" } else { "$false" };
    format!(
        concat!(
            "$ErrorActionPreference='SilentlyContinue';",
            "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
            "$e=[char]0x00E9;$eg=[char]0x00E8;$a=[char]0x00E0;$oc=[char]0x00F4;$o=[char]0x00F3;$sz=[char]0x00DF;",
            "$reProc='{proc_filter}';",
            "$targetPid=[int]{pid_val};",
            "$singlePass={single_pass_flag};",
            "$reIbContainer='^(InfoBarContainerView|BraveInfoBarContainerView)$';",
            "$reIbCls='^(ConfirmInfoBarWithNormalLabel|ConfirmInfoBar|BraveConfirmInfoBar|InfoBarView|BraveInfoBarView)$';",
            "$reBanner=\"controlled by automated test|automated test software|automated software|remote debugging|started debugging|is debugging this browser|contr${{oc}}l${{e}} par un logiciel|logiciel de test automatis${{e}}|logiciel automatis${{e}}|a commenc${{e}} ${{a}} d${{e}}boguer|commenc${{e}} ${{a}} d${{e}}boguer|d${{e}}bogage ${{a}} distance|d${{e}}bogage distant|automatisierte testsoftware|software de prueba automatizado|depuraci${{o}}n remota|software di test automatizzato|debug remoto\";",
            "$reDanger=\"turn off|disable|open settings|settings|d${{e}}sactiv|desactiv|param${{eg}}tres|parametre|r${{e}}glages|reglage|einstellungen|configuraci|impostazioni|cancel|annuler|stop|arr${{e}}ter|learn more|en savoir plus|help|aide\";",
            "$reClose=\"^(Close|Dismiss|Hide|Fermer|Masquer|Ignorer|OK|Got it|Schlie${{sz}}en|Cerrar|Chiudi)$\";",
            "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "$docType=[System.Windows.Automation.ControlType]::Document;",
            "$btnType=[System.Windows.Automation.ControlType]::Button;",
            "$walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;",
            "$procCache=@{{}};",
            // A window that closes meanwhile makes these calls throw: that is the end of its list, not of the script.
            "function First-Node($n){{try{{return $walker.GetFirstChild($n)}}catch{{return $null}}}};",
            "function Next-Node($n){{try{{return $walker.GetNextSibling($n)}}catch{{return $null}}}};",
            "$deadline=[DateTime]::UtcNow.AddSeconds({secs});",
            "$dismissed=0;$lastWins=0;$scanPass=0;$lastPn='';$lastBtn='';$script:win32Ready=$false;",
            "function Ensure-Win32(){{",
            "  if($script:win32Ready){{return}};",
            "  try{{Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public static class ReboundBannerWin32{{[DllImport(\"user32.dll\")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);[DllImport(\"user32.dll\")]public static extern bool ScreenToClient(IntPtr h,ref POINT p);[StructLayout(LayoutKind.Sequential)]public struct POINT{{public int X;public int Y;}}}}'}}catch{{}};",
            "  $script:win32Ready=$true;",
            "}}",
            "function PostClick-Silent($btn,[IntPtr]$targetHwnd){{",
            "  if($targetHwnd -eq [IntPtr]::Zero){{return $false}};",
            "  Ensure-Win32;",
            "  try{{",
            "    $r=$btn.Current.BoundingRectangle;",
            "    if($r.Width -le 0 -or $r.Height -le 0 -or $r.X -lt -10000 -or $r.Y -lt -10000){{return $false}};",
            "    $pt=New-Object ReboundBannerWin32+POINT;",
            "    $pt.X=[int]($r.X+($r.Width/2));$pt.Y=[int]($r.Y+($r.Height/2));",
            "    if([ReboundBannerWin32]::ScreenToClient($targetHwnd,[ref]$pt)){{",
            "      $lp=[IntPtr](($pt.Y -shl 16) -bor ($pt.X -band 0xFFFF));",
            "      [void][ReboundBannerWin32]::PostMessage($targetHwnd,0x0201,[IntPtr]1,$lp);",
            "      Start-Sleep -Milliseconds 25;",
            "      [void][ReboundBannerWin32]::PostMessage($targetHwnd,0x0202,[IntPtr]0,$lp);",
            "      return $true;",
            "    }}",
            "  }}catch{{}};",
            "  return $false;",
            "}}",
            "function Get-SubtreeText($node){{",
            "  $sb=New-Object System.Text.StringBuilder;",
            "  $st=New-Object System.Collections.Stack;",
            "  $st.Push(@($node,0));",
            "  while($st.Count -gt 0){{",
            "    $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "    if($d -gt 8){{continue}};",
            "    $ct=$el.Current.ControlType;",
            "    if($ct -eq $docType){{continue}};",
            "    $nm=$el.Current.Name;",
            "    if($nm){{[void]$sb.Append(' ');[void]$sb.Append($nm)}};",
            "    $ch=First-Node $el;",
            "    while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=Next-Node $ch}};",
            "  }}",
            "  return $sb.ToString();",
            "}}",
            "function Find-CloseButton($bar){{",
            "  $st=New-Object System.Collections.Stack;",
            "  $st.Push(@($bar,0));",
            "  while($st.Count -gt 0){{",
            "    $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "    if($d -gt 8){{continue}};",
            "    $ct=$el.Current.ControlType;",
            "    if($ct -eq $docType){{continue}};",
            "    if($ct -eq $btnType -and $el.Current.IsEnabled){{",
            "      $bn=$el.Current.Name;$aid=$el.Current.AutomationId;$bcls=$el.Current.ClassName;",
            "      if($bn -match $reDanger -or $aid -match $reDanger){{continue}};",
            "      if(($bn -match $reClose) -or ($aid -match 'close|dismiss') -or ($bcls -eq 'ImageButton' -and $bn -match $reClose)){{",
            "        return $el;",
            "      }}",
            "    }}",
            "    $ch=First-Node $el;",
            "    while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=Next-Node $ch}};",
            "  }}",
            "  return $null;",
            "}}",
            "while([DateTime]::UtcNow -lt $deadline){{",
            "  $scanPass++;",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  $lastWins=0;$hitThisPass=0;",
            "  foreach($w in $wins){{",
            "    $pid0=[int]$w.Current.ProcessId;",
            "    if($targetPid -gt 0 -and $scanPass -le 2 -and $pid0 -ne $targetPid){{continue}};",
            "    if(-not $procCache.ContainsKey($pid0)){{",
            "      try{{$procCache[$pid0]=(Get-Process -Id $pid0 -ErrorAction Stop).ProcessName}}catch{{$procCache[$pid0]=''}};",
            "    }}",
            "    $pn=$procCache[$pid0];",
            "    if($pn -notmatch $reProc){{continue}};",
            "    $lastWins++;",
            "    $wHwnd=[IntPtr]$w.Current.NativeWindowHandle;",
            "    $st=New-Object System.Collections.Stack;",
            "    $st.Push(@($w,0));",
            "    while($st.Count -gt 0){{",
            "      $it=$st.Pop();$el=$it[0];$d=$it[1];",
            "      if($d -gt 16){{continue}};",
            "      $ct=$el.Current.ControlType;",
            "      if($ct -eq $docType){{continue}};",
            "      $cls=$el.Current.ClassName;",
            "      if(($cls -match $reIbCls) -or (($cls -match 'InfoBar') -and ($cls -notmatch $reIbContainer) -and ($cls -notmatch 'Container'))){{",
            "        $txt=Get-SubtreeText $el;",
            "        if($txt -match $reBanner){{",
            "          $cb=Find-CloseButton $el;",
            "          if($cb -ne $null){{",
            "            $clicked=$false;$inv=$null;",
            "            if($cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$inv)){{",
            "              try{{$inv.Invoke();$clicked=$true}}catch{{}};",
            "            }}",
            "            if((-not $clicked) -or ($scanPass -ge 2)){{",
            "              if(PostClick-Silent $cb $wHwnd){{$clicked=$true}};",
            "            }}",
            "            if($clicked){{$dismissed++;$hitThisPass++;$lastPn=$pn;$lastBtn=$cb.Current.Name}};",
            "          }}",
            "        }}",
            "        continue;",
            "      }}",
            "      $ch=First-Node $el;",
            "      while($ch -ne $null){{$st.Push(@($ch,($d+1)));$ch=Next-Node $ch}};",
            "    }}",
            "  }}",
            "  if($dismissed -gt 0 -and $hitThisPass -eq 0){{Write-Output ('DISMISSED:'+$lastPn+':'+$lastBtn+':bars='+$dismissed);exit 0}};",
            "  if($singlePass -and $hitThisPass -eq 0){{break}};",
            "  Start-Sleep -Milliseconds 400;",
            "}}",
            "if($dismissed -gt 0){{Write-Output ('DISMISSED:'+$lastPn+':'+$lastBtn+':bars='+$dismissed)}}else{{Write-Output ('NO_BANNER:'+$lastWins)}};"
        ),
        proc_filter = proc_filter,
        pid_val = pid_val,
        secs = secs,
        single_pass_flag = single_pass_flag
    )
}

#[cfg(target_os = "windows")]
static BANNER_DISMISS_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "windows")]
static BANNER_DISMISS_LAST_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(target_os = "windows")]
struct BannerInFlightGuard;

#[cfg(target_os = "windows")]
impl Drop for BannerInFlightGuard {
    fn drop(&mut self) {
        BANNER_DISMISS_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Runs a script out of sight and gives what it wrote; one that lasts longer than `limit` is stopped.
#[cfg(target_os = "windows")]
pub(super) fn run_hidden_powershell(script: &str, limit: Duration) -> Result<String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut child = StdCommand::new(windows_powershell_exe())
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Sta", "-EncodedCommand"])
        .arg(base64_encode(&utf16))
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // Read as it comes: a script that fills the pipe would wait for a reader until the limit.
    let mut pipe = child.stdout.take().context("no output")?;
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = pipe.read_to_end(&mut said);
        said
    });
    let until = Instant::now() + limit;
    while child.try_wait()?.is_none() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("stopped after {} s", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let said = reader.join().unwrap_or_default();
    Ok(String::from_utf8_lossy(&said).into_owned())
}

#[cfg(target_os = "windows")]
fn spawn_cdp_banner_dismisser_inner(
    browser_hint: &str,
    target_pid: Option<u32>,
    wait_secs: u64,
    min_interval_secs: u64,
) -> Option<tokio::task::JoinHandle<()>> {
    use std::sync::atomic::Ordering;

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if min_interval_secs > 0 {
        let last = BANNER_DISMISS_LAST_MS.load(Ordering::Relaxed);
        if last > 0 && now_ms.saturating_sub(last) < min_interval_secs.saturating_mul(1000) {
            return None;
        }
    }
    if BANNER_DISMISS_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return None;
    }
    BANNER_DISMISS_LAST_MS.store(now_ms, Ordering::Relaxed);

    let hint_owned = browser_hint.to_string();
    let script = build_windows_hide_banner_script_with_timeout(browser_hint, target_pid, wait_secs);
    Some(tokio::task::spawn_blocking(move || {
        let _guard = BannerInFlightGuard;
        // The script ends by itself; a browser that does not answer must not keep it for ever.
        let txt = match run_hidden_powershell(&script, Duration::from_secs(wait_secs + 20)) {
            Ok(txt) => txt.trim().to_string(),
            Err(e) => {
                crate::debug_log::warn("aistudio.banner", format!("[{hint_owned}] {e}"));
                return;
            }
        };
        if !txt.is_empty() && !txt.starts_with("NO_BANNER:") {
            crate::debug_log::info("aistudio.banner", format!("[{hint_owned}] {txt}"));
        }
    }))
}

#[cfg(target_os = "windows")]
pub(crate) fn spawn_cdp_banner_dismisser(browser_hint: &str, target_pid: Option<u32>) -> Option<tokio::task::JoinHandle<()>> {
    spawn_cdp_banner_dismisser_inner(browser_hint, target_pid, 7, 0)
}

#[cfg(target_os = "windows")]
pub(crate) fn spawn_cdp_banner_dismisser_throttled(
    browser_hint: &str,
    target_pid: Option<u32>,
    min_interval_secs: u64,
) -> Option<tokio::task::JoinHandle<()>> {
    spawn_cdp_banner_dismisser_inner(browser_hint, target_pid, 1, min_interval_secs)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_cdp_banner_dismisser(_browser_hint: &str, _target_pid: Option<u32>) -> Option<tokio::task::JoinHandle<()>> {
    None
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_cdp_banner_dismisser_throttled(
    _browser_hint: &str,
    _target_pid: Option<u32>,
    _min_interval_secs: u64,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

pub fn clean_browser_window_title(raw: &str) -> String {
    let mut s = raw
        .replace(['\u{200b}', '\u{feff}'], "")
        .trim()
        .to_string();
    for suffix in [
        " - Google Chrome",
        " - Google Chrome Beta",
        " - Google Chrome Canary",
        " - Brave",
        " - Microsoft Edge",
        " - Microsoft\u{200b} Edge",
        " - Vivaldi",
        " - Chromium",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
            break;
        }
    }
    s
}

pub(super) fn browser_meta_from_proc_name(proc_name: &str) -> (&'static str, &'static str) {
    match proc_name.trim().to_ascii_lowercase().as_str() {
        "chrome" => ("chrome", "Chrome"),
        "brave" => ("brave", "Brave"),
        "msedge" => ("edge", "Edge"),
        "vivaldi" => ("vivaldi", "Vivaldi"),
        "chromium" => ("chromium", "Chromium"),
        _ => ("chromium", "Chromium"),
    }
}

#[allow(dead_code)]
pub fn build_windows_list_browsers_script() -> String {
    concat!(
        "$ErrorActionPreference='SilentlyContinue';",
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;",
        "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
        "$root=[System.Windows.Automation.AutomationElement]::RootElement;",
        "$avatarCond=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ClassNameProperty,'AvatarToolbarButton');",
        "$wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
        "foreach($w in $wins){",
        "  $pid2=[int]$w.Current.ProcessId;",
        "  $pn=''; try{$pn=(Get-Process -Id $pid2).ProcessName}catch{};",
        "  if($pn -notmatch '^(chrome|brave|msedge|vivaldi|chromium)$'){continue};",
        "  $hwnd=[int64]$w.Current.NativeWindowHandle;",
        "  $title=($w.Current.Name -replace \"[\\r\\n\\t]+\",' ').Trim();",
        "  if(-not $title){continue};",
        "  $prof='';",
        "  try{$av=$w.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$avatarCond); if($av -ne $null){$prof=($av.Current.Name -replace \"[\\r\\n\\t]+\",' ').Trim()}}catch{};",
        "  Write-Output \"$hwnd`t$pid2`t$pn`t$prof`t$title\";",
        "}"
    )
    .to_string()
}

#[allow(dead_code)]
pub fn parse_windows_browser_probe_output(raw: &str, endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    let mut out = Vec::new();
    let mut seen_hwnd = HashSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.splitn(5, '\t').collect();
        if parts.len() < 5 {
            continue;
        }
        let Ok(hwnd) = parts[0].trim().parse::<u64>() else { continue; };
        let Ok(pid) = parts[1].trim().parse::<u32>() else { continue; };
        if hwnd == 0 || !seen_hwnd.insert(hwnd) {
            continue;
        }
        let (browser_id, browser_name) = browser_meta_from_proc_name(parts[2]);
        let profile = parts[3].trim().to_string();
        let title = clean_browser_window_title(parts[4]);
        let cdp_port = endpoints
            .iter()
            .find(|ep| ep.pid == Some(pid))
            .map(|ep| ep.port)
            .or_else(|| {
                let matching: Vec<&CdpEndpoint> = endpoints
                    .iter()
                    .filter(|ep| endpoint_matches_browser(ep, browser_id))
                    .collect();
                if matching.len() == 1 && matching[0].pid.is_none() {
                    Some(matching[0].port)
                } else {
                    None
                }
            });
        out.push(OpenBrowserWindow {
            hwnd,
            pid,
            browser_id: browser_id.to_string(),
            browser_name: browser_name.to_string(),
            profile,
            title,
            cdp_port,
        });
    }
    out
}

#[allow(dead_code)]
pub fn enrich_endpoints_with_windows(endpoints: &mut [CdpEndpoint], windows: &[OpenBrowserWindow]) {
    for ep in endpoints.iter_mut() {
        ep.profiles.clear();
        ep.window_titles.clear();
        let mut seen_p = HashSet::new();
        for w in windows {
            let matched = w.cdp_port == Some(ep.port)
                || (ep.pid.is_some() && ep.pid == Some(w.pid));
            if !matched {
                continue;
            }
            if !w.profile.is_empty() && seen_p.insert(w.profile.to_ascii_lowercase()) {
                ep.profiles.push(w.profile.clone());
            }
            if !w.title.is_empty() && ep.window_titles.len() < 6 {
                ep.window_titles.push(w.title.clone());
            }
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub fn discover_open_browser_windows(endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    match run_hidden_powershell(&build_windows_list_browsers_script(), Duration::from_secs(20)) {
        Ok(text) => parse_windows_browser_probe_output(&text, endpoints),
        Err(_) => Vec::new(),
    }
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn discover_open_browser_windows(_endpoints: &[CdpEndpoint]) -> Vec<OpenBrowserWindow> {
    Vec::new()
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub fn build_windows_focus_browser_script(hwnd: Option<u64>, pid: Option<u32>, browser_hint: &str) -> String {
    let hwnd_val = hwnd.unwrap_or(0);
    let pid_val = pid.unwrap_or(0);
    let proc_filter = match browser_hint.trim().to_ascii_lowercase().as_str() {
        "chrome" | "chrome-beta" | "chrome-canary" | "chromium" => "^chrome$",
        "brave" => "^brave$",
        "edge" | "edge-beta" => "^msedge$",
        "vivaldi" => "^vivaldi$",
        _ => "^(chrome|brave|msedge|vivaldi|chromium)$",
    };
    format!(
        concat!(
            "$ErrorActionPreference='SilentlyContinue';",
            "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;",
            "Add-Type -TypeDefinition @'\n",
            "using System; using System.Runtime.InteropServices; using System.Text;\n",
            "public static class ReboundWinFocus {{\n",
            "  [DllImport(\"user32.dll\")] public static extern bool IsWindow(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool IsIconic(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int cmd);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool SetForegroundWindow(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool BringWindowToTop(IntPtr h);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool FlashWindow(IntPtr h, bool invert);\n",
            "  [DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow();\n",
            "  [DllImport(\"user32.dll\")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);\n",
            "  [DllImport(\"user32.dll\")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);\n",
            "  [DllImport(\"user32.dll\")] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);\n",
            "  [DllImport(\"kernel32.dll\")] public static extern uint GetCurrentThreadId();\n",
            "}}\n",
            "'@;",
            "$target=[IntPtr]::Zero;",
            "$reqHwnd=[int64]{hwnd_val};",
            "$reqPid=[int]{pid_val};",
            "if($reqHwnd -gt 0){{ $cand=[IntPtr]$reqHwnd; if([ReboundWinFocus]::IsWindow($cand)){{$target=$cand}} }}",
            "if($target -eq [IntPtr]::Zero){{",
            "  Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;",
            "  $root=[System.Windows.Automation.AutomationElement]::RootElement;",
            "  $wins=$root.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition);",
            "  foreach($w in $wins){{",
            "    $wpid=[int]$w.Current.ProcessId;",
            "    if($reqPid -gt 0 -and $wpid -ne $reqPid){{continue}};",
            "    if($reqPid -eq 0){{ $pn=''; try{{$pn=(Get-Process -Id $wpid).ProcessName}}catch{{}}; if($pn -notmatch '{proc_filter}'){{continue}} }}",
            "    $h=[IntPtr][int64]$w.Current.NativeWindowHandle;",
            "    if([ReboundWinFocus]::IsWindow($h)){{$target=$h; break}}",
            "  }}",
            "}}",
            "if($target -eq [IntPtr]::Zero){{ Write-Output 'NOT_FOUND'; exit 1 }}",
            "if([ReboundWinFocus]::IsIconic($target)){{ [void][ReboundWinFocus]::ShowWindow($target, 9) }}",
            "$fg=[ReboundWinFocus]::GetForegroundWindow();",
            "$dummy=0; $fgTid=[ReboundWinFocus]::GetWindowThreadProcessId($fg,[ref]$dummy);",
            "$tTid=[ReboundWinFocus]::GetWindowThreadProcessId($target,[ref]$dummy);",
            "$curTid=[ReboundWinFocus]::GetCurrentThreadId();",
            "if($fgTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$fgTid,$true) }}",
            "if($tTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$tTid,$true) }}",
            "[void][ReboundWinFocus]::BringWindowToTop($target);",
            "[void][ReboundWinFocus]::SetForegroundWindow($target);",
            "[void][ReboundWinFocus]::FlashWindow($target,$true);",
            "if($fgTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$fgTid,$false) }}",
            "if($tTid -ne $curTid){{ [void][ReboundWinFocus]::AttachThreadInput($curTid,$tTid,$false) }}",
            "$sb=New-Object System.Text.StringBuilder 512;",
            "[void][ReboundWinFocus]::GetWindowText($target,$sb,512);",
            "Write-Output (\"FOCUSED`t\" + $target.ToInt64() + \"`t\" + $sb.ToString());"
        ),
        hwnd_val = hwnd_val,
        pid_val = pid_val,
        proc_filter = proc_filter
    )
}

#[cfg(target_os = "windows")]
pub fn focus_browser_window_blocking(hwnd: Option<u64>, pid: Option<u32>, browser_hint: &str) -> Result<Value> {
    let script = build_windows_focus_browser_script(hwnd, pid, browser_hint);
    let stdout = run_hidden_powershell(&script, Duration::from_secs(20)).context("Failed to focus browser window")?;
    for line in stdout.lines() {
        if let Some(rest) = line.trim().strip_prefix("FOCUSED\t") {
            let parts: Vec<&str> = rest.splitn(2, '\t').collect();
            let h = parts.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let title = parts.get(1).map(|s| clean_browser_window_title(s)).unwrap_or_default();
            return Ok(json!({ "ok": true, "hwnd": h, "title": title }));
        }
    }
    bail!("No matching open browser window found.")
}

#[cfg(not(target_os = "windows"))]
pub fn focus_browser_window_blocking(_hwnd: Option<u64>, _pid: Option<u32>, _browser_hint: &str) -> Result<Value> {
    bail!("Focusing browser windows is currently supported on Windows.")
}

pub fn discover_installed_browsers() -> Vec<InstalledBrowser> {
    let mut out = Vec::new();
    let mut seen_ids: HashSet<&'static str> = HashSet::new();
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let candidates: Vec<(&'static str, &'static str, String)> = vec![
            ("chrome", "Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string()),
            ("chrome", "Chrome", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe".to_string()),
            ("chrome", "Chrome", format!(r"{local}\Google\Chrome\Application\chrome.exe")),
            ("brave", "Brave", r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".to_string()),
            ("brave", "Brave", r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe".to_string()),
            ("brave", "Brave", format!(r"{local}\BraveSoftware\Brave-Browser\Application\brave.exe")),
            ("edge", "Edge", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".to_string()),
            ("edge", "Edge", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe".to_string()),
            ("edge", "Edge", format!(r"{local}\Microsoft\Edge\Application\msedge.exe")),
            ("vivaldi", "Vivaldi", format!(r"{local}\Vivaldi\Application\vivaldi.exe")),
            ("vivaldi", "Vivaldi", r"C:\Program Files\Vivaldi\Application\vivaldi.exe".to_string()),
            ("chromium", "Chromium", format!(r"{local}\Chromium\Application\chrome.exe")),
            ("chrome-beta", "Chrome Beta", r"C:\Program Files\Google\Chrome Beta\Application\chrome.exe".to_string()),
            ("chrome-canary", "Chrome Canary", format!(r"{local}\Google\Chrome SxS\Application\chrome.exe")),
            ("edge-beta", "Edge Beta", r"C:\Program Files (x86)\Microsoft\Edge Beta\Application\msedge.exe".to_string()),
        ];
        for (id, name, path) in candidates {
            if !path.is_empty() && !seen_ids.contains(id) && Path::new(&path).is_file() {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path,
                });
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            ("chrome", "Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            ("brave", "Brave", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
            ("edge", "Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            ("vivaldi", "Vivaldi", "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi"),
            ("chromium", "Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ];
        for (id, name, path) in candidates {
            if !seen_ids.contains(id) && Path::new(path).is_file() {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path: path.to_string(),
                });
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let candidates = [
            ("chrome", "Chrome", "google-chrome"),
            ("brave", "Brave", "brave-browser"),
            ("brave", "Brave", "brave"),
            ("edge", "Edge", "microsoft-edge"),
            ("vivaldi", "Vivaldi", "vivaldi"),
            ("chromium", "Chromium", "chromium"),
            ("chromium", "Chromium", "chromium-browser"),
        ];
        for (id, name, cmd) in candidates {
            if !seen_ids.contains(id) && command_exists(cmd) {
                seen_ids.insert(id);
                out.push(InstalledBrowser {
                    id: id.to_string(),
                    name: name.to_string(),
                    path: cmd.to_string(),
                });
            }
        }
    }
    out
}

pub fn endpoint_matches_browser(ep: &CdpEndpoint, preferred: &str) -> bool {
    let pref = preferred.trim().to_ascii_lowercase();
    if pref.is_empty() || pref == "auto" {
        return true;
    }
    if let Some(port_str) = pref.strip_prefix("port:") {
        if let Ok(p) = port_str.trim().parse::<u16>() {
            return ep.port == p;
        }
    }
    let b = ep.browser.trim().to_ascii_lowercase();
    if b == pref {
        return true;
    }
    match pref.as_str() {
        "chrome" => b == "chrome" || b == "google chrome",
        "brave" => b.contains("brave"),
        "edge" => b == "edge" || b == "msedge" || b.contains("microsoft edge"),
        "vivaldi" => b.contains("vivaldi"),
        "chromium" => b.contains("chromium"),
        "chrome-beta" => b == "chrome beta",
        "chrome-canary" => b == "chrome canary",
        "edge-beta" => b == "edge beta",
        "aistudio-window" | "dedicated" => b == "ai studio window",
        _ => b.contains(&pref),
    }
}

pub(super) fn find_chromium_binary(preferred_browser: Option<&str>) -> Result<InstalledBrowser> {
    let installed = discover_installed_browsers();
    if installed.is_empty() {
        bail!("No Chrome, Edge, Brave, Vivaldi, or Chromium browser found on this machine.");
    }
    if let Some(pref) = preferred_browser.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")) {
        let low = pref.to_ascii_lowercase();
        if let Some(hit) = installed.iter().find(|b| {
            b.id.eq_ignore_ascii_case(&low)
                || b.name.eq_ignore_ascii_case(&low)
                || b.name.to_ascii_lowercase().contains(&low)
        }) {
            return Ok(hit.clone());
        }
        let avail: Vec<String> = installed.iter().map(|b| b.name.clone()).collect();
        bail!("Requested browser '{pref}' is not installed. Available: {}.", avail.join(", "));
    }
    Ok(installed.into_iter().next().unwrap())
}

pub(super) fn build_dedicated_browser_args(
    profile_dir: &Path,
    cdp_port: u16,
    hide_banner: bool,
) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", profile_dir.display()),
        format!("--remote-debugging-port={cdp_port}"),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
    ];
    if hide_banner {
        args.push("--disable-infobars".to_string());
        args.push("--silent-debugger-extension-api".to_string());
    }
    args.push(aistudio_new_chat_url());
    args
}

pub async fn launch_dedicated_browser(cdp_port: u16, preferred_browser: Option<&str>) -> Result<CdpEndpoint> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(600))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let pref_clean = preferred_browser
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));

    if pref_clean.is_none() {
        if let Some(existing) = probe_http_cdp_port(&client, cdp_port, "AI Studio Window").await {
            return Ok(existing);
        }
    }

    let chosen = find_chromium_binary(pref_clean)?;
    if let Some(mut existing) = probe_http_cdp_port(&client, cdp_port, &chosen.name).await {
        if endpoint_matches_browser(&existing, &chosen.id) || existing.browser.eq_ignore_ascii_case("Chrome") {
            existing.browser = format!("{} (AI Studio)", chosen.name);
            return Ok(existing);
        }
    }

    let profile_sub = if chosen.id == "chrome" || pref_clean.is_none() {
        "aistudio-browser".to_string()
    } else {
        format!("aistudio-browser-{}", chosen.id)
    };
    let profile_dir = easy_mcp_home().join(profile_sub);
    let _ = fs::create_dir_all(&profile_dir);

    let hide_banner = load_aistudio_prefs().hide_remote_debugging_banner;
    let launch_args = build_dedicated_browser_args(&profile_dir, cdp_port, hide_banner);

    StdCommand::new(&chosen.path)
        .args(&launch_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Failed to launch browser: {}", chosen.path))?;

    for _ in 0..35 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(mut ep) = probe_http_cdp_port(&client, cdp_port, &chosen.name).await {
            ep.browser = format!("{} (AI Studio)", chosen.name);
            return Ok(ep);
        }
    }
    bail!("Browser {} launched, but CDP port {cdp_port} did not become ready in time.", chosen.name);
}
