use std::{ffi::OsStr,os::windows::ffi::OsStrExt,ptr::null_mut};
use windows_sys::Win32::{Foundation::*,Graphics::Gdi::*,System::LibraryLoader::GetModuleHandleW,UI::{WindowsAndMessaging::*,Controls::EM_SETSEL}};

const NAV:[&str;5]=["Dashboard","Dictation editor","History","Models","Settings"];
static mut PAGE:usize=0;
static mut HEDIT:HWND=null_mut();
static mut STATUS:usize=0;
static mut FONT:HFONT=null_mut();
fn u(s:&str)->Vec<u16>{OsStr::new(s).encode_wide().chain([0]).collect()}
unsafe fn text(dc:HDC,x:i32,y:i32,s:&str,color:u32,size:i32,bold:bool){
 let f=unsafe{CreateFontW(-size,0,0,0,if bold{700}else{400},0,0,0,1,0,0,5,0,u("Segoe UI Variable").as_ptr())};
 unsafe{SelectObject(dc,f as HGDIOBJ);SetBkMode(dc,TRANSPARENT as i32);SetTextColor(dc,color);TextOutW(dc,x,y,u(s).as_ptr(),s.encode_utf16().count() as i32);DeleteObject(f as HGDIOBJ);}
}
unsafe fn fill(dc:HDC,x:i32,y:i32,w:i32,h:i32,color:u32){
 let brush=unsafe{CreateSolidBrush(color)};let r=RECT{left:x,top:y,right:x+w,bottom:y+h};unsafe{FillRect(dc,&r,brush);DeleteObject(brush as HGDIOBJ);}
}
unsafe fn button(parent:HWND,s:&str,id:u16,x:i32,y:i32,w:i32,h:i32,primary:bool){
 let t=u(s);let style=WS_CHILD|WS_VISIBLE|WS_TABSTOP|BS_PUSHBUTTON as u32;
 let b=unsafe{CreateWindowExW(0,u("BUTTON").as_ptr(),t.as_ptr(),style as u32,x,y,w,h,parent,id as usize as HMENU,GetModuleHandleW(null_mut()),null_mut())};
 let f=unsafe{CreateFontW(-15,0,0,0,600,0,0,0,1,0,0,5,0,u("Segoe UI Variable").as_ptr())};unsafe{SendMessageW(b,WM_SETFONT,f as WPARAM,1);if primary{SetWindowLongW(b,GWL_STYLE,GetWindowLongW(b,GWL_STYLE)|BS_DEFPUSHBUTTON);}}
}
pub fn open()->Result<(),String>{unsafe{
 let name=u("TypeFastNative");let module=GetModuleHandleW(null_mut());
 let wc=WNDCLASSW{lpfnWndProc:Some(proc),hInstance:module,lpszClassName:name.as_ptr(),hCursor:LoadCursorW(null_mut(),IDC_ARROW),hbrBackground:null_mut(),..Default::default()};
 RegisterClassW(&wc);
 let hwnd=CreateWindowExW(0,name.as_ptr(),u("TypeFast  •  Local voice typing").as_ptr(),WS_OVERLAPPEDWINDOW|WS_VISIBLE,CW_USEDEFAULT,CW_USEDEFAULT,1120,780,null_mut(),null_mut(),module,null_mut());
 if hwnd.is_null(){return Err("Could not create the TypeFast window".into())}
 let mut msg=MSG::default();while GetMessageW(&mut msg,null_mut(),0,0)>0{TranslateMessage(&msg);DispatchMessageW(&msg);}
}Ok(())}
unsafe fn page(parent:HWND){
  let mut r=RECT::default();unsafe{GetClientRect(parent,&mut r)};
 let scale=(r.right as f32/1120.).clamp(0.7,1.4);let s=|v:f32|(v*scale) as i32;
 for i in 1..=5{unsafe{DestroyWindow(GetDlgItem(parent,100+i));}}
 if !unsafe{HEDIT}.is_null(){unsafe{DestroyWindow(HEDIT);HEDIT=null_mut();}}
 unsafe{fill(GetDC(parent),0,0,r.right,r.bottom,0x00f7f8fb);}
 let dc=unsafe{GetDC(parent)};
 unsafe{fill(dc,0,0,s(224.),r.bottom,0x00ffffff);fill(dc,s(223.),0,1,r.bottom,0x00e8ebf1);}
 unsafe{text(dc,s(26.),s(28.),"TYPEFAST",0x00242238,s(23.),true);text(dc,s(27.),s(54.),"LOCAL VOICE TYPING",0x00828a9a,s(10.),true);}
 for (i,n) in NAV.iter().enumerate(){let yy=s(100+i as f32*52.);let active=i==unsafe{PAGE};if active{unsafe{fill(dc,s(14.),yy,s(195.),s(42.),0x00f0efff);text(dc,s(28.),yy+s(27.),n,0x006451dd,s(14.),true);}}else{unsafe{text(dc,s(28.),yy+s(27.),n,0x005d6473,s(14.),false);}}}
 unsafe{fill(dc,s(14.),r.bottom-s(90.),s(195.),s(70.),0x00f6f7fa);text(dc,s(27.),r.bottom-s(62.),"Offline by default",0x003b4351,s(12.),true);text(dc,s(27.),r.bottom-s(40.),"Audio stays on this device",0x00727a89,s(10.),false);}
 let x=s(260.);unsafe{text(dc,x,s(54.),NAV[unsafe{PAGE}],0x00242238,s(25.),true);text(dc,x,s(80.),"Your speech, ready to use anywhere.",0x00727a89,s(12.),false);}
 if unsafe{PAGE}==0{
  unsafe{fill(dc,x,s(108.),r.right-x-s(32.),s(145.),0x006451dd);text(dc,x+s(24.),s(146.),"Ready when you are",0x00ffffff,s(22.),true);text(dc,x+s(24.),s(176.),"Hold Right Ctrl to start a private dictation",0x00e7e4ff,s(13.),false);text(dc,x+s(24.),s(218.),"Right Ctrl",0x00ffffff,s(11.),true);}
  let cw=(r.right-x-s(52.))/3;
  for(i,(a,b))in[("Speech engine","TinyASR · local"),("Language","Automatic"),("Microphone","Default input")].iter().enumerate(){let xx=x+i*(cw+s(12.));unsafe{fill(dc,xx,s(270.),cw,s(94.),0x00ffffff);text(dc,xx+s(16.),s(298.),a,0x00727a89,s(11.),false);text(dc,xx+s(16.),s(332.),b,0x00242238,s(15.),true);}}
  unsafe{text(dc,x,s(410.),"Recent activity",0x00242238,s(17.),true);text(dc,x,s(444.),"Your saved transcriptions will appear here.",0x00727a89,s(12.),false);}
  unsafe{button(parent,"Open editor",106,x,s(474.),s(136.),s(40.),true);}
 }else if unsafe{PAGE}==1{
  unsafe{text(dc,x,s(111.),"Speak naturally. Edit before you use it.",0x00727a89,s(12.),false);}
  let edit=unsafe{CreateWindowExW(WS_EX_CLIENTEDGE,u("EDIT").as_ptr(),u("Your transcription will appear here.").as_ptr(),WS_CHILD|WS_VISIBLE|WS_TABSTOP|ES_MULTILINE|ES_AUTOVSCROLL|ES_WANTRETURN|WS_VSCROLL,x,s(138.),r.right-x-s(32.),s(380.),parent,200 as HMENU,GetModuleHandleW(null_mut()),null_mut())};unsafe{HEDIT=edit;}
  unsafe{button(parent,"●  Start dictation",101,x,s(540.),s(170.),s(44.),true);button(parent,"Copy",102,x+s(184.),s(540.),s(96.),s(44.),false);button(parent,"Clear",103,x+s(296.),s(540.),s(96.),s(44.),false);}
  unsafe{text(dc,x,s(608.),"Shortcut  Right Ctrl       Processing  On this device       Language  Automatic",0x00727a89,s(11.),false);}
 }else{
  let (title,desc)=match unsafe{PAGE}{2=>("Your history","Transcriptions are stored locally on this device."),3=>("Speech models","TinyASR Arabic and English packs are available offline."),_=>("Preferences","Choose how TypeFast records and delivers your speech.")};
  unsafe{fill(dc,x,s(115.),r.right-x-s(32.),s(130.),0x00ffffff);text(dc,x+s(22.),s(154.),title,0x00242238,s(19.),true);text(dc,x+s(22.),s(194.),desc,0x00727a89,s(12.),false);}
 }
 unsafe{ReleaseDC(parent,dc);}
}
unsafe extern "system" fn proc(h:HWND,m:u32,w:WPARAM,l:LPARAM)->LRESULT{match m{
 WM_CREATE=>{unsafe{page(h)};0},
 WM_SIZE=>{unsafe{page(h)};0},
 WM_COMMAND=>{let id=(w&0xffff)as u16;if (101..=105).contains(&id){unsafe{PAGE=(id-101)as usize;page(h)}}else if id==106{unsafe{PAGE=1;page(h)}}else if id==101&&unsafe{PAGE}==1{unsafe{SetWindowTextW(HEDIT,u("Hold Right Ctrl while speaking.").as_ptr())}}else if id==102{unsafe{SendMessageW(HEDIT,EM_SETSEL,0,-1isize as LPARAM);SendMessageW(HEDIT,WM_COPY,0,0)}}else if id==103{unsafe{SetWindowTextW(HEDIT,u("").as_ptr())}};0},
 WM_PAINT=>{let mut ps=PAINTSTRUCT::default();unsafe{BeginPaint(h,&mut ps);EndPaint(h,&ps);page(h)};0},
 WM_DESTROY=>{unsafe{PostQuitMessage(0)};0},
 _=>unsafe{DefWindowProcW(h,m,w,l)}
}}

