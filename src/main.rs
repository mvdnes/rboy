#![crate_name = "rboy"]

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample};
use rboy::device::Device;
use std::io::{self, Read};
use std::sync::mpsc::{self, Receiver, RecvError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use winit::event_loop::EventLoopProxy;

use crate::app::BackgroundMode;

mod app;
mod tint;

const EXITCODE_SUCCESS: i32 = 0;
const EXITCODE_CPULOADFAILS: i32 = 2;

#[derive(Default)]
struct RenderOptions {
    pub linear_interpolation: bool,
}

enum GBEvent {
    KeyUp(rboy::KeypadKey),
    KeyDown(rboy::KeypadKey),
    SpeedUp,
    SpeedDown,
    Sleep,
    Wake,
    Mute,
    Unmute,
}

#[derive(Debug)]
struct ArgParseError {
    message: String,
}

impl ArgParseError {
    fn new<T: Into<String>>(message: T) -> Self {
        ArgParseError {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ArgParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ArgParseError {}

fn parse_scale_var(arg: &str) -> Result<u32, ArgParseError> {
    match arg.parse::<u32>() {
        Err(e) => Err(ArgParseError::new(format!("Could not parse scale: {}", e))),
        Ok(s) if s < 1 => Err(ArgParseError::new("Scale must be at least 1")),
        Ok(s) if s > 8 => Err(ArgParseError::new("Scale may be at most 8")),
        Ok(s) => Ok(s),
    }
}

fn main() {
    let exit_status = real_main();
    if exit_status != EXITCODE_SUCCESS {
        std::process::exit(exit_status);
    }
}

fn real_main() -> i32 {
    let matches = clap::Command::new("rboy")
        .version("0.1")
        .author("Mathijs van de Nes")
        .about("A Gameboy Colour emulator written in Rust")
        .arg(
            clap::Arg::new("filename")
                .help("Sets the ROM file to load")
                .required(true),
        )
        .arg(
            clap::Arg::new("serial")
                .help("Prints the data from the serial port to stdout")
                .short('s')
                .long("serial")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("printer")
                .help("Emulates a gameboy printer")
                .short('p')
                .long("printer")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("classic")
                .help("Forces the emulator to run in classic Gameboy mode")
                .short('c')
                .long("classic")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("scale")
                .help("Sets the scale of the interface. Default: 2")
                .short('x')
                .long("scale")
                .value_parser(parse_scale_var),
        )
        .arg(
            clap::Arg::new("background")
                .help("Stop the emulator while the window is unfocused")
                .short('b')
                .long("back")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("audio")
                .help("Enables audio")
                .short('a')
                .long("audio")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("skip-checksum")
                .help("Skips verification of the cartridge checksum")
                .long("skip-checksum")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("test-mode")
                .help("Starts the emulator in a special test mode")
                .long("test-mode")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("state-path")
                .help("Starts the emulator from a saved state file at the specified path")
                .long("load-state"),
        )
        .get_matches();

    let test_mode = matches.get_one::<bool>("test-mode").copied().unwrap();
    let opt_reload: Option<String> = matches
        .get_one::<String>("state-path")
        .map(|s| s.to_string());
    let opt_serial = matches.get_one::<bool>("serial").copied().unwrap();
    let opt_printer = matches.get_one::<bool>("printer").copied().unwrap();
    let opt_classic = matches.get_one::<bool>("classic").copied().unwrap();
    let opt_audio = matches.get_one::<bool>("audio").copied().unwrap();
    let opt_skip_checksum = matches.get_one::<bool>("skip-checksum").copied().unwrap();
    let filename = matches.get_one::<String>("filename").unwrap();
    let scale = matches.get_one::<u32>("scale").copied().unwrap_or(2);
    let opt_background = if matches.get_one::<bool>("background").copied().unwrap() {
        BackgroundMode::Pause
    } else {
        BackgroundMode::Play
    };

    if test_mode {
        return run_test_mode(filename, opt_classic, opt_skip_checksum);
    }

    let mut is_new_start = true;
    let cpu = opt_reload
        .as_ref()
        .filter(|path| std::path::Path::new(path).exists())
        .and_then(|path| {
            is_new_start = false;
            Device::load_state(path)
        })
        .or_else(|| construct_cpu(filename, opt_classic, opt_skip_checksum, opt_reload.clone()));

    if cpu.is_none() {
        return EXITCODE_CPULOADFAILS;
    }
    let mut cpu = cpu.unwrap();

    if opt_printer {
        cpu.attach_printer();
    } else {
        cpu.set_stdout(opt_serial);
    }

    let mut cpal_audio_stream = None;
    let mut audio_buffer = None;
    if opt_audio {
        let player = CpalPlayer::get();
        match player {
            Some((v, s)) => {
                audio_buffer = Some(v.buffer());
                cpu.enable_audio(Box::new(v) as Box<dyn rboy::AudioPlayer>, !is_new_start);
                cpal_audio_stream = Some(s);
            }
            None => {
                warn("Could not open audio device");
                return EXITCODE_CPULOADFAILS;
            }
        }
    }
    let romname = cpu.romname();

    let (sender1, receiver1) = mpsc::channel();

    let mut app = app::App::new(romname, scale, opt_background, sender1);

    let event_loop = winit::event_loop::EventLoop::with_user_event()
        .build()
        .unwrap();

    let proxy = event_loop.create_proxy();

    let cputhread = thread::spawn(move || run_cpu(cpu, audio_buffer, proxy, receiver1));

    event_loop.run_app(&mut app).unwrap();
    // CPU thread stops when run_app returns because proxy is disconnected when event_loop is dropped.

    drop(app);
    drop(cpal_audio_stream);
    let _ = cputhread.join();

    EXITCODE_SUCCESS
}

fn warn(message: &str) {
    eprintln!("{}", message);
}

fn construct_cpu(
    filename: &str,
    classic_mode: bool,
    skip_checksum: bool,
    reload_mode: Option<String>,
) -> Option<Box<Device>> {
    let opt_c = match classic_mode {
        true => Device::new(filename, skip_checksum, reload_mode),
        false => Device::new_cgb(filename, skip_checksum, reload_mode),
    };
    let c = match opt_c {
        Ok(cpu) => cpu,
        Err(message) => {
            warn(message);
            return None;
        }
    };

    Some(Box::new(c))
}

fn run_cpu(
    mut cpu: Box<Device>,
    audio: Option<Arc<Mutex<AudioBuffer>>>,
    sender: EventLoopProxy<Vec<u8>>,
    receiver: Receiver<GBEvent>,
) {
    let period = std::time::Duration::from_millis(16);
    let mut limit_speed = true;

    let waitticks = (4194304f64 / 1000.0 * 16.0).round() as u32;
    let mut ticks = 0;

    'outer: loop {
        let start = std::time::Instant::now();
        while ticks < waitticks {
            ticks += cpu.do_cycle();
            if cpu.check_and_reset_gpu_updated() {
                let data = cpu.get_gpu_data().to_vec();
                // Send the GPU data to the app event loop.
                if sender.send_event(data).is_err() {
                    // The application is closing.
                    break 'outer;
                }
            }
        }

        ticks -= waitticks;

        'recv: loop {
            match receiver.try_recv() {
                Ok(event) => match event {
                    GBEvent::KeyUp(key) => cpu.keyup(key),
                    GBEvent::KeyDown(key) => cpu.keydown(key),
                    GBEvent::SpeedUp => limit_speed = false,
                    GBEvent::SpeedDown => {
                        limit_speed = true;
                        cpu.sync_audio();
                    }
                    GBEvent::Wake => (),
                    GBEvent::Sleep => {
                        // Wait until we are told to wake or the application closes.
                        if sleep(&receiver).is_err() {
                            // The application is closing.
                            break 'recv;
                        }
                    }
                    GBEvent::Mute => {
                        if let Some(audio) = audio.as_ref() {
                            audio.lock().unwrap().set_mute(true)
                        }
                    }
                    GBEvent::Unmute => {
                        if let Some(audio) = audio.as_ref() {
                            audio.lock().unwrap().set_mute(false)
                        }
                    }
                },
                Err(TryRecvError::Empty) => break 'recv,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }

        if limit_speed {
            // Wait for the remainder of the period, or yield to avoid hogging the CPU.
            if let Some(remaining) = period.checked_sub(start.elapsed()) {
                std::thread::sleep(remaining);
            } else {
                std::thread::yield_now();
            }
        } else {
            std::thread::yield_now();
        }
    }
}

/// Sleep until receiving the [`GBEvent::Wake`], or error if the channel
/// has disconnected because the application is closing.
fn sleep(receiver: &Receiver<GBEvent>) -> Result<(), RecvError> {
    loop {
        if matches!(receiver.recv()?, GBEvent::Wake) {
            return Ok(());
        }
    }
}

/// An object that stores the shared state of the audio buffer.
struct AudioBuffer {
    /// The audio data.
    data: Vec<(f32, f32)>,
    /// True if the audio is muted.
    mute: bool,
}

impl AudioBuffer {
    /// Create an empty unmuted audio buffer.
    pub fn new() -> Self {
        Self {
            data: Vec::new(),
            mute: false,
        }
    }
    /// True if the audio is muted.
    pub fn is_mute(&self) -> bool {
        self.mute
    }
    /// Set the audio to mute or not.
    pub fn set_mute(&mut self, is_mute: bool) {
        self.mute = is_mute;
    }
}

impl std::ops::Deref for AudioBuffer {
    type Target = Vec<(f32, f32)>;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl std::ops::DerefMut for AudioBuffer {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data
    }
}

struct CpalPlayer {
    buffer: Arc<Mutex<AudioBuffer>>,
    sample_rate: u32,
}

impl CpalPlayer {
    fn buffer(&self) -> Arc<Mutex<AudioBuffer>> {
        self.buffer.clone()
    }
    fn get() -> Option<(CpalPlayer, cpal::Stream)> {
        let device = match cpal::default_host().default_output_device() {
            Some(e) => e,
            None => return None,
        };

        // We want a config with:
        // chanels = 2
        // SampleFormat F32
        // Rate at around 44100

        let wanted_samplerate = cpal::SampleRate(44100);
        let supported_configs = match device.supported_output_configs() {
            Ok(e) => e,
            Err(_) => return None,
        };
        let mut supported_config = None;
        for f in supported_configs {
            if f.channels() == 2 && f.sample_format() == cpal::SampleFormat::F32 {
                if f.min_sample_rate() <= wanted_samplerate
                    && wanted_samplerate <= f.max_sample_rate()
                {
                    supported_config = Some(f.with_sample_rate(wanted_samplerate));
                } else {
                    supported_config = Some(f.with_max_sample_rate());
                }
                break;
            }
        }
        if supported_config.is_none() {
            return None;
        }

        let selected_config = supported_config.unwrap();

        let sample_format = selected_config.sample_format();
        let config: cpal::StreamConfig = selected_config.into();

        let err_fn = |err| eprintln!("An error occurred on the output audio stream: {}", err);

        let shared_buffer = Arc::new(Mutex::new(AudioBuffer::new()));
        let stream_buffer = shared_buffer.clone();

        let player = CpalPlayer {
            buffer: shared_buffer,
            sample_rate: config.sample_rate.0,
        };

        let stream = match sample_format {
            cpal::SampleFormat::I8 => device.build_output_stream(
                &config,
                move |data: &mut [i8], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_output_stream(
                &config,
                move |data: &mut [i32], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I64 => device.build_output_stream(
                &config,
                move |data: &mut [i64], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U8 => device.build_output_stream(
                &config,
                move |data: &mut [u8], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                &config,
                move |data: &mut [u16], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U32 => device.build_output_stream(
                &config,
                move |data: &mut [u32], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U64 => device.build_output_stream(
                &config,
                move |data: &mut [u64], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::F64 => device.build_output_stream(
                &config,
                move |data: &mut [f64], _callback_info: &cpal::OutputCallbackInfo| {
                    cpal_thread(data, &stream_buffer)
                },
                err_fn,
                None,
            ),
            sf => panic!("Unsupported sample format {}", sf),
        }
        .unwrap();

        stream.play().unwrap();

        Some((player, stream))
    }
}

fn cpal_thread<T: Sample + FromSample<f32>>(
    outbuffer: &mut [T],
    audio_buffer: &Arc<Mutex<AudioBuffer>>,
) {
    // Ensure that if no data is written, then the outbuffer will be silent.
    outbuffer.fill(T::from_sample(0.0));
    let mut inbuffer = audio_buffer.lock().unwrap();
    // Drop all the audio data if the audio is muted.
    if inbuffer.is_mute() {
        inbuffer.clear();
        return;
    }
    let outlen = ::std::cmp::min(outbuffer.len() / 2, inbuffer.len());
    for (i, (in_l, in_r)) in inbuffer.drain(..outlen).enumerate() {
        outbuffer[i * 2] = T::from_sample(in_l);
        outbuffer[i * 2 + 1] = T::from_sample(in_r);
    }
}

impl rboy::AudioPlayer for CpalPlayer {
    fn play(&mut self, buf_left: &[f32], buf_right: &[f32]) {
        debug_assert!(buf_left.len() == buf_right.len());

        let mut buffer = self.buffer.lock().unwrap();

        for (l, r) in buf_left.iter().zip(buf_right) {
            if buffer.len() > self.sample_rate as usize {
                // Do not fill the buffer with more than 1 second of data
                // This speeds up the resync after the turning on and off the speed limiter
                return;
            }
            buffer.push((*l, *r));
        }
    }

    fn samples_rate(&self) -> u32 {
        self.sample_rate
    }

    fn underflowed(&self) -> bool {
        (*self.buffer.lock().unwrap()).len() == 0
    }
}

struct NullAudioPlayer {}

impl rboy::AudioPlayer for NullAudioPlayer {
    fn play(&mut self, _buf_left: &[f32], _buf_right: &[f32]) {
        // Do nothing
    }

    fn samples_rate(&self) -> u32 {
        44100
    }

    fn underflowed(&self) -> bool {
        false
    }
}

fn run_test_mode(filename: &str, classic_mode: bool, skip_checksum: bool) -> i32 {
    let opt_cpu = match classic_mode {
        true => Device::new(filename, skip_checksum, None),
        false => Device::new_cgb(filename, skip_checksum, None),
    };
    let mut cpu = match opt_cpu {
        Err(errmsg) => {
            warn(errmsg);
            return EXITCODE_CPULOADFAILS;
        }
        Ok(cpu) => cpu,
    };

    cpu.set_stdout(true);
    cpu.enable_audio(Box::new(NullAudioPlayer {}), false);

    // from masonforest, https://stackoverflow.com/a/55201400 (CC BY-SA 4.0)
    let stdin_channel = spawn_stdin_channel();
    loop {
        match stdin_channel.try_recv() {
            Ok(stdin_byte) => match stdin_byte {
                b'q' => break,
                b's' => {
                    let data = cpu.get_gpu_data().to_vec();
                    print_screenshot(data);
                }
                v => {
                    eprintln!("MSG:Unknown stdinvalue {}", v);
                }
            },
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        for _ in 0..1000 {
            cpu.do_cycle();
        }
    }
    EXITCODE_SUCCESS
}

fn spawn_stdin_channel() -> Receiver<u8> {
    let (tx, rx) = mpsc::channel::<u8>();
    thread::spawn(move || loop {
        let mut buffer = [0];
        match io::stdin().read(&mut buffer) {
            Ok(1) => tx.send(buffer[0]).unwrap(),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => break,
        };
    });
    rx
}

fn print_screenshot(data: Vec<u8>) {
    eprint!("SCREENSHOT:");
    for b in data {
        eprint!("{:02x}", b);
    }
    eprintln!();
}
