use super::*;

const DEVICE_RATE: u32 = 48_000;
const MIN_RING_FRAMES: u32 = 128;
const DEFAULT_RING_FRAMES: u32 = 24_000;
const MAX_RING_FRAMES: u32 = 96_000;
const MAX_OUTPUTS: usize = 16;
const MAX_AUDIO_DATA: usize = 64;
const MAX_AUDIO_DATA_BYTES: u64 = 1 << 20;
const SAMPLE_SIZE: usize = 4;

pub(super) struct Output {
    pub(super) instance: u32,
    position: a::AudioPosition,
    channel_count: u32,
    threshold: u32,
    clock_remainder: u64,
    underrunning: bool,
    resample_rate: u32,
    resample_remainder: u64,
}

pub(super) struct Data {
    pub(super) instance: u32,
    decoder: Option<u32>,
    info: a::AudioDataInfo,
    samples: Vec<u8>,
}

impl Output {
    fn new(instance: u32, descriptor: a::AudioOutputDescriptor) -> Self {
        let sample_rate = match descriptor.sample_rate {
            0 => DEVICE_RATE,
            rate => rate,
        };
        let channel_count = match descriptor.channel_count {
            0 => 2,
            count => count,
        };
        let buffer_frames = match descriptor.buffer_frames {
            0 => DEFAULT_RING_FRAMES,
            frames => frames.clamp(MIN_RING_FRAMES, MAX_RING_FRAMES),
        };
        let threshold = match descriptor.writable_threshold {
            0 => buffer_frames / 2,
            frames => frames.min(buffer_frames),
        };
        Self {
            instance,
            channel_count,
            threshold,
            position: a::AudioPosition {
                sample_rate,
                device_sample_rate: DEVICE_RATE,
                buffer_frames,
                device_generation: 1,
                state: a::audio_output_state::PAUSED,
                ..Default::default()
            },
            clock_remainder: 0,
            underrunning: false,
            resample_rate: 0,
            resample_remainder: 0,
        }
    }

    fn free(&self) -> u32 {
        self.position.buffer_frames - self.position.queued_frames
    }

    fn accept(&mut self, frames: u32) {
        self.position.queued_frames += frames;
        self.position.frames_written = self
            .position
            .frames_written
            .saturating_add(u64::from(frames));
    }

    fn write_data(&mut self, frame_count: u32, source_rate: u32) -> u32 {
        if self.resample_rate != source_rate {
            self.resample_remainder = 0;
            self.resample_rate = source_rate;
        }
        let source_rate = u64::from(source_rate);
        let output_rate = u64::from(self.position.sample_rate);
        let capacity = (u64::from(self.free()) + 1) * source_rate - 1;
        let accepted =
            ((capacity - self.resample_remainder) / output_rate).min(u64::from(frame_count));
        let converted = accepted * output_rate + self.resample_remainder;
        self.resample_remainder = converted % source_rate;
        self.accept((converted / source_rate) as u32);
        accepted as u32
    }

    fn advance(&mut self, elapsed: u64) -> bool {
        if self.position.state != a::audio_output_state::RUNNING {
            return false;
        }
        let elapsed_scaled = u128::from(elapsed) * u128::from(self.position.sample_rate)
            + u128::from(self.clock_remainder);
        let frames = (elapsed_scaled / 1_000_000_000) as u64;
        self.clock_remainder = (elapsed_scaled % 1_000_000_000) as u64;
        if frames == 0 {
            return false;
        }

        let free_before = self.free();
        let consumed = frames.min(u64::from(self.position.queued_frames));
        self.position.queued_frames -= consumed as u32;
        self.position.frames_played = self.position.frames_played.saturating_add(consumed);
        let silence = frames - consumed;
        if silence > 0 {
            self.position.underrun_frames = self.position.underrun_frames.saturating_add(silence);
            if !self.underrunning || consumed > 0 {
                self.position.underrun_count = self.position.underrun_count.saturating_add(1);
            }
        }
        self.underrunning = silence > 0;
        free_before < self.threshold && self.free() >= self.threshold
    }
}

impl Data {
    fn copy_to(
        &self,
        guest: &Guest<'_>,
        options: a::AudioDataCopyOptions,
        buffer: u32,
        capacity: u32,
        size_ptr: u32,
    ) -> Result<u32, RuntimeError> {
        if options.next_in_chain != 0 {
            return Ok(status::UNSUPPORTED);
        }
        let format = match options.format {
            a::audio_sample_format::DEFAULT => self.info.format,
            format => format,
        };
        let planar = format == a::audio_sample_format::F32_PLANAR;
        if !matches!(
            format,
            a::audio_sample_format::F32 | a::audio_sample_format::F32_PLANAR
        ) {
            return Ok(status::UNSUPPORTED);
        }
        if (planar && options.plane_index >= self.info.channel_count)
            || (!planar && options.plane_index != 0)
            || options.frame_offset > self.info.frame_count
        {
            return Ok(status::INVALID_ARGUMENT);
        }
        let remaining = self.info.frame_count - options.frame_offset;
        let frame_count = match options.frame_count {
            0 => remaining,
            count if count <= remaining => count,
            _ => return Ok(status::INVALID_ARGUMENT),
        };
        let channels = self.info.channel_count as usize;
        let output_channels = if planar { 1 } else { channels };
        let size = frame_count as usize * output_channels * SAMPLE_SIZE;
        guest.check(size_ptr, u32::SIZE)?;
        if (capacity as usize) < size {
            guest.put(size_ptr, size as u32)?;
            return Ok(status::BUFFER_TOO_SMALL);
        }
        if size == 0 {
            guest.put(size_ptr, 0u32)?;
            return Ok(status::SUCCESS);
        }

        let mut bytes = vec![0; size];
        for (i, output) in bytes
            .as_chunks_mut::<SAMPLE_SIZE>()
            .0
            .iter_mut()
            .enumerate()
        {
            let channel = if planar {
                options.plane_index as usize
            } else {
                i % channels
            };
            let frame = options.frame_offset as usize + i / output_channels;
            let sample = if self.info.format == a::audio_sample_format::F32_PLANAR {
                channel * self.info.frame_count as usize + frame
            } else {
                frame * channels + channel
            };
            let start = sample * SAMPLE_SIZE;
            output.copy_from_slice(&self.samples[start..start + SAMPLE_SIZE]);
        }
        guest.put_bytes(buffer, &bytes)?;
        guest.put(size_ptr, size as u32)?;
        Ok(status::SUCCESS)
    }
}

impl State {
    pub(super) fn advance_audio(&mut self, elapsed: u64) {
        // Stable ordering when several streams cross their thresholds at once.
        let mut writable = self
            .audio_outputs
            .iter_mut()
            .filter_map(|(&id, output)| output.advance(elapsed).then_some(id))
            .collect::<Vec<_>>();
        writable.sort_unstable();
        for id in writable {
            self.audio_writable(id);
        }
    }

    fn audio_writable(&mut self, id: u32) {
        let output = &self.audio_outputs[&id];
        let kind = a::event_type::AUDIO_OUTPUT_WRITABLE;
        let header = self.header::<a::AudioOutputWritableEvent>(kind, id, 0, 0);
        let event = a::AudioOutputWritableEvent {
            header,
            free_frames: output.free(),
            reserved: 0,
        };
        self.mailbox(output.instance, id, kind, event);
    }

    fn audio_state(&mut self, id: u32) {
        let output = &self.audio_outputs[&id];
        let position = &output.position;
        let kind = a::event_type::AUDIO_OUTPUT_STATE_CHANGED;
        let header = self.header::<a::AudioOutputStateChangedEvent>(kind, id, 0, 0);
        let event = a::AudioOutputStateChangedEvent {
            header,
            state: position.state,
            device_generation: position.device_generation,
            sample_rate: position.sample_rate,
            device_sample_rate: position.device_sample_rate,
            buffer_frames: position.buffer_frames,
            reserved: 0,
        };
        self.mailbox(output.instance, id, kind, event);
    }

    fn remove_audio_writable(&mut self, instance: u32, id: u32) {
        self.instances
            .get_mut(&instance)
            .unwrap()
            .records
            .retain(|record| {
                !record.mailbox
                    || record.source != id
                    || a::EventHeader::read(&record.bytes).event_type
                        != a::event_type::AUDIO_OUTPUT_WRITABLE
            });
    }

    pub(super) fn audio_dispatch(
        &mut self,
        name: &str,
        guest: &Guest<'_>,
        args: &[Value],
    ) -> Result<u32, RuntimeError> {
        let arg = |index: usize| args[index].unwrap_i32() as u32;
        let id = arg(0);
        match name {
            "wmediaInstanceGetAudioOutputInfo" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                guest.put(
                    arg(1),
                    a::AudioOutputInfo {
                        preferred_sample_rate: DEVICE_RATE,
                        max_channel_count: 2,
                        min_buffer_frames: MIN_RING_FRAMES,
                        default_buffer_frames: DEFAULT_RING_FRAMES,
                        max_buffer_frames: MAX_RING_FRAMES,
                        flags: a::audio_output_info_flags::NULL_SINK,
                        ..Default::default()
                    },
                )?;
            }
            "wmediaInstanceCreateAudioOutput" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                let descriptor: a::AudioOutputDescriptor = if arg(1) == 0 {
                    Default::default()
                } else {
                    guest.get(arg(1))?
                };
                if descriptor.next_in_chain != 0
                    || descriptor.channel_mask != 0
                    || !matches!(
                        descriptor.format,
                        a::audio_sample_format::DEFAULT | a::audio_sample_format::F32
                    )
                {
                    return Ok(status::UNSUPPORTED);
                }
                if descriptor.channel_count > 2
                    || (descriptor.sample_rate != 0 && !valid_sample_rate(descriptor.sample_rate))
                {
                    return Ok(status::INVALID_ARGUMENT);
                }
                if self.audio_outputs.len() >= MAX_OUTPUTS {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                guest.check(arg(2), u32::SIZE)?;
                let Some(output) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(2), output)?;
                self.audio_outputs
                    .insert(output, Output::new(id, descriptor));
                self.audio_state(output);
            }
            "wmediaAudioOutputWrite" => {
                let Some(output) = self.audio_outputs.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let frames = arg(2).min(output.free());
                if frames != 0 {
                    guest.check(
                        arg(1),
                        frames as usize * output.channel_count as usize * SAMPLE_SIZE,
                    )?;
                }
                guest.put(arg(3), frames)?;
                output.accept(frames);
                if frames > 0 {
                    output.resample_rate = 0;
                    output.resample_remainder = 0;
                }
            }
            "wmediaAudioOutputWriteData" => {
                let Some(info) = self.delivered_audio(arg(1)).map(|data| data.info) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let Some(output) = self.audio_outputs.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let offset = arg(2);
                let count = arg(3);
                if offset.saturating_add(count) > info.frame_count {
                    return Ok(status::INVALID_ARGUMENT);
                }
                guest.check(arg(4), u32::SIZE)?;
                let frames = output.write_data(count, info.sample_rate);
                guest.put(arg(4), frames)?;
            }
            "wmediaAudioOutputGetPosition" => {
                let Some(output) = self.audio_outputs.get(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                guest.put(
                    arg(1),
                    a::AudioPosition {
                        host_time: self.time,
                        ..output.position
                    },
                )?;
            }
            "wmediaAudioOutputStart" | "wmediaAudioOutputPause" => {
                let Some(output) = self.audio_outputs.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let state = if name.ends_with("Start") {
                    a::audio_output_state::RUNNING
                } else {
                    a::audio_output_state::PAUSED
                };
                if output.position.state != state {
                    let instance = output.instance;
                    output.position.state = state;
                    output.underrunning = false;
                    if state == a::audio_output_state::PAUSED {
                        self.remove_audio_writable(instance, id);
                    }
                    self.audio_state(id);
                }
            }
            "wmediaAudioOutputDiscard" => {
                let Some(output) = self.audio_outputs.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                if arg(1) != 0 {
                    guest.put(arg(1), u64::from(output.position.queued_frames))?;
                }
                output.position.queued_frames = 0;
                output.resample_rate = 0;
                output.resample_remainder = 0;
            }
            "wmediaAudioOutputSetVolume" => {
                if !self.audio_outputs.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                if !(0.0..=1.0).contains(&args[1].unwrap_f32()) {
                    return Ok(status::INVALID_ARGUMENT);
                }
                // The null sink discards every sample at every gain.
            }
            "wmediaAudioOutputDestroy" => {
                if let Some(output) = self.audio_outputs.remove(&id) {
                    self.remove_unread(output.instance, id, true);
                }
            }
            "wmediaInstanceCreateAudioData" => {
                return self.create_audio_data(guest, id, arg(1), arg(2), arg(3), arg(4))
            }
            "wmediaAudioDataGetInfo" => {
                let Some(data) = self.delivered_audio(id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                guest.put(arg(1), data.info)?;
            }
            "wmediaAudioDataClone" => {
                let Some(data) = self.delivered_audio(id).cloned() else {
                    return Ok(status::INVALID_HANDLE);
                };
                if self.audio_data.len() >= MAX_AUDIO_DATA {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                guest.check(arg(1), u32::SIZE)?;
                let Some(clone) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), clone)?;
                self.audio_data.insert(clone, data);
            }
            "wmediaAudioDataCopyTo" => {
                let Some(data) = self.delivered_audio(id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let options = if arg(1) == 0 {
                    Default::default()
                } else {
                    guest.get(arg(1))?
                };
                return data.copy_to(guest, options, arg(2), arg(3), arg(4));
            }
            "wmediaAudioDataClose" => {
                if self.delivered_audio(id).is_some() {
                    self.close_audio_data(id);
                }
            }
            _ => return self.audio_decoder_dispatch(name, guest, args),
        }
        Ok(status::SUCCESS)
    }

    fn create_audio_data(
        &mut self,
        guest: &Guest<'_>,
        instance: u32,
        descriptor: u32,
        samples: u32,
        size: u32,
        out: u32,
    ) -> Result<u32, RuntimeError> {
        if !self.instances.contains_key(&instance) {
            return Ok(status::INVALID_HANDLE);
        }
        let descriptor: a::AudioDataDescriptor = guest.get(descriptor)?;
        let format = match descriptor.format {
            a::audio_sample_format::DEFAULT => a::audio_sample_format::F32,
            format => format,
        };
        if descriptor.next_in_chain != 0
            || !matches!(
                format,
                a::audio_sample_format::F32 | a::audio_sample_format::F32_PLANAR
            )
        {
            return Ok(status::UNSUPPORTED);
        }
        if !valid_sample_rate(descriptor.sample_rate)
            || !matches!(descriptor.channel_count, 1 | 2)
            || descriptor.frame_count == 0
        {
            return Ok(status::INVALID_ARGUMENT);
        }
        let needed = u64::from(descriptor.frame_count)
            * u64::from(descriptor.channel_count)
            * SAMPLE_SIZE as u64;
        if needed > MAX_AUDIO_DATA_BYTES || self.audio_data.len() >= MAX_AUDIO_DATA {
            return Ok(status::LIMIT_EXCEEDED);
        }
        if u64::from(size) != needed {
            return Ok(status::INVALID_ARGUMENT);
        }
        guest.check(out, u32::SIZE)?;
        let samples = guest.get_bytes(samples, needed as usize)?;
        let Some(data) = self.id() else {
            return Ok(status::LIMIT_EXCEEDED);
        };
        guest.put(out, data)?;
        let info = a::AudioDataInfo {
            timestamp: descriptor.timestamp,
            duration: descriptor.duration,
            cookie: descriptor.cookie,
            flags: descriptor.flags,
            format,
            sample_rate: descriptor.sample_rate,
            channel_count: descriptor.channel_count,
            frame_count: descriptor.frame_count,
            reserved: 0,
        };
        self.audio_data.insert(
            data,
            Arc::new(Data {
                instance,
                decoder: None,
                info,
                samples,
            }),
        );
        Ok(status::SUCCESS)
    }
}

fn valid_sample_rate(rate: u32) -> bool {
    (8_000..=192_000).contains(&rate)
}

const AUDIO_CODEC: &[u8] = b"wmedia-test-audio";
const AUDIO_MAGIC: u32 = u32::from_le_bytes(*b"WMA0");
const MAX_CHUNK_FRAMES: u32 = 4096;

pub(super) fn supports(guest: &Guest<'_>, query: a::SupportQuery) -> Result<bool, RuntimeError> {
    Ok(
        (query.sample_rate == 0 || valid_sample_rate(query.sample_rate))
            && query.channel_count <= 2
            && codec_matches(guest, query.codec, AUDIO_CODEC)?,
    )
}

pub(super) struct Decoder {
    pub(super) instance: u32,
    config: a::AudioDecoderConfig,
    config_serial: u32,
    epoch: u32,
    key_required: bool,
    stalled: bool,
}

impl State {
    fn delivered_audio(&self, id: u32) -> Option<&Arc<Data>> {
        if self.unread_outputs.contains(&id) {
            return None;
        }
        self.audio_data.get(&id)
    }

    fn audio_open(&self, decoder: u32) -> u32 {
        self.audio_data
            .values()
            .filter(|data| data.decoder == Some(decoder))
            .map(Arc::as_ptr)
            .collect::<HashSet<_>>()
            .len() as u32
    }

    fn audio_progress(&mut self, id: u32, stalled: bool) {
        let decoder = &self.audio_decoders[&id];
        let kind = if stalled {
            a::event_type::DECODER_STALLED
        } else {
            a::event_type::DECODER_WRITABLE
        };
        let header =
            self.header::<a::DecoderWritableEvent>(kind, id, decoder.epoch, decoder.config_serial);
        self.mailbox(
            decoder.instance,
            id,
            kind,
            a::DecoderWritableEvent {
                header,
                pending_chunks: 0,
                open_frames: self.audio_open(id),
            },
        );
        self.audio_decoders.get_mut(&id).unwrap().stalled = stalled;
    }

    fn close_audio_data(&mut self, id: u32) {
        let Some(decoder_id) = self.audio_data.remove(&id).and_then(|data| data.decoder) else {
            return;
        };
        if self.audio_decoders.get(&decoder_id).is_some_and(|decoder| {
            decoder.stalled && self.audio_open(decoder_id) < decoder.config.max_open_data
        }) {
            self.audio_progress(decoder_id, false);
        }
    }

    fn audio_decoder_dispatch(
        &mut self,
        name: &str,
        guest: &Guest<'_>,
        args: &[Value],
    ) -> Result<u32, RuntimeError> {
        let arg = |index: usize| args[index].unwrap_i32() as u32;
        let id = arg(0);
        match name {
            "wmediaInstanceCreateAudioDecoder" => {
                if !self.instances.contains_key(&id) {
                    return Ok(status::INVALID_HANDLE);
                }
                if self.decoders.len() + self.audio_decoders.len() >= MAX_DECODERS {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                guest.check(arg(1), u32::SIZE)?;
                let Some(decoder) = self.id() else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                guest.put(arg(1), decoder)?;
                self.audio_decoders.insert(
                    decoder,
                    Decoder {
                        instance: id,
                        config: a::AudioDecoderConfig {
                            max_open_data: MAX_OPEN,
                            ..Default::default()
                        },
                        config_serial: 0,
                        epoch: 0,
                        key_required: true,
                        stalled: false,
                    },
                );
            }
            "wmediaAudioDecoderConfigure" => {
                return self.audio_configure(guest, id, arg(1), arg(2))
            }
            "wmediaAudioDecoderDecode" => return self.audio_decode(guest, id, arg(1)),
            "wmediaAudioDecoderDrain" => {
                let Some(decoder) = self.audio_decoders.get(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                if decoder.config_serial == 0 {
                    return Ok(status::INVALID_STATE);
                }
                let instance = decoder.instance;
                if !self.room(instance) {
                    return Ok(status::LIMIT_EXCEEDED);
                }
                let header = self.header::<a::DrainCompletedEvent>(
                    a::event_type::DRAIN_COMPLETED,
                    id,
                    decoder.epoch,
                    decoder.config_serial,
                );
                self.audio_decoders.get_mut(&id).unwrap().key_required = true;
                let tag = args[1].unwrap_i64() as u64;
                self.enqueue(
                    instance,
                    id,
                    None,
                    a::DrainCompletedEvent {
                        header,
                        tag,
                        status: status::SUCCESS,
                        reserved: 0,
                    },
                );
            }
            "wmediaAudioDecoderReset" => {
                let Some(decoder) = self.audio_decoders.get_mut(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let Some(epoch) = decoder.epoch.checked_add(1) else {
                    return Ok(status::LIMIT_EXCEEDED);
                };
                if arg(1) != 0 {
                    guest.put(arg(1), epoch)?;
                }
                decoder.epoch = epoch;
                decoder.key_required = true;
                decoder.stalled = false;
                let instance = decoder.instance;
                self.remove_unread(instance, id, false);
            }
            "wmediaAudioDecoderGetState" => {
                let Some(decoder) = self.audio_decoders.get(&id) else {
                    return Ok(status::INVALID_HANDLE);
                };
                let configured = decoder.config_serial != 0;
                guest.put(
                    arg(1),
                    a::DecoderState {
                        state: if configured {
                            a::decoder_state_value::CONFIGURED
                        } else {
                            a::decoder_state_value::UNCONFIGURED
                        },
                        epoch: decoder.epoch,
                        config_serial: decoder.config_serial,
                        flags: (u32::from(decoder.key_required)
                            * a::decoder_state_flags::KEY_REQUIRED)
                            | (u32::from(decoder.stalled)
                                * a::decoder_state_flags::STALLED_ON_OUTPUTS),
                        max_pending_chunks: 1,
                        open_frames: self.audio_open(id),
                        max_open_frames: decoder.config.max_open_data,
                        support_class: if configured {
                            a::support_class::SOFTWARE
                        } else {
                            a::support_class::NONE
                        },
                        ..Default::default()
                    },
                )?;
            }
            "wmediaAudioDecoderDestroy" => {
                if let Some(decoder) = self.audio_decoders.remove(&id) {
                    self.remove_unread(decoder.instance, id, true);
                }
            }
            _ => return Ok(status::UNIMPLEMENTED),
        }
        Ok(status::SUCCESS)
    }

    fn audio_configure(
        &mut self,
        guest: &Guest<'_>,
        id: u32,
        ptr: u32,
        serial: u32,
    ) -> Result<u32, RuntimeError> {
        let Some(decoder) = self.audio_decoders.get(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        let mut config: a::AudioDecoderConfig = guest.get(ptr)?;
        if config.next_in_chain != 0 || !codec_matches(guest, config.codec, AUDIO_CODEC)? {
            return Ok(status::UNSUPPORTED);
        }
        if !valid_sample_rate(config.sample_rate) || !matches!(config.channel_count, 1 | 2) {
            return Ok(status::INVALID_ARGUMENT);
        }
        let instance = decoder.instance;
        if !self.room(instance) {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let Some(config_serial) = decoder.config_serial.checked_add(1) else {
            return Ok(status::LIMIT_EXCEEDED);
        };
        if serial != 0 {
            guest.put(serial, config_serial)?;
        }
        config.codec = a::StringView::default();
        config.description = 0;
        config.description_size = 0;
        config.max_open_data = if config.max_open_data == 0 {
            MAX_OPEN
        } else {
            config.max_open_data.clamp(2, MAX_OPEN)
        };
        let header = self.header::<a::DecoderConfiguredEvent>(
            a::event_type::DECODER_CONFIGURED,
            id,
            decoder.epoch,
            config_serial,
        );
        let decoder = self.audio_decoders.get_mut(&id).unwrap();
        decoder.config_serial = config_serial;
        decoder.config = config;
        decoder.key_required = true;
        self.enqueue(
            instance,
            id,
            None,
            a::DecoderConfiguredEvent {
                header,
                support_class: a::support_class::SOFTWARE,
                max_open_frames: config.max_open_data,
                max_pending_chunks: 1,
                reorder_depth: 0,
            },
        );
        Ok(status::SUCCESS)
    }

    fn audio_decode(&mut self, guest: &Guest<'_>, id: u32, ptr: u32) -> Result<u32, RuntimeError> {
        let Some(decoder) = self.audio_decoders.get(&id) else {
            return Ok(status::INVALID_HANDLE);
        };
        if decoder.config_serial == 0 {
            return Ok(status::INVALID_STATE);
        }
        let chunk: a::Chunk = guest.get(ptr)?;
        if chunk.next_in_chain != 0 {
            return Ok(status::UNSUPPORTED);
        }
        if chunk.size as usize != CHUNK_SIZE {
            return Ok(status::INVALID_ARGUMENT);
        }
        if decoder.key_required && chunk.flags & a::chunk_flags::KEY == 0 {
            return Ok(status::KEY_REQUIRED);
        }
        // Synthetic WMA0 packet: magic, frame count, three reserved words, seed,
        // injection (1 = drop, 2 = session loss), reserved. Samples are f32.
        let [magic, frames, _, _, _, seed, inject, _]: [u32; 8] =
            Wire::read(&guest.get_bytes(chunk.data, CHUNK_SIZE)?);
        if magic != AUDIO_MAGIC || !(1..=MAX_CHUNK_FRAMES).contains(&frames) || inject > 2 {
            return Ok(status::INVALID_ARGUMENT);
        }
        let instance = decoder.instance;
        if !self.room(instance) {
            return Ok(status::LIMIT_EXCEEDED);
        }
        let epoch = decoder.epoch;
        let config_serial = decoder.config_serial;
        if inject == 1 {
            let header = self.header::<a::ChunkDroppedEvent>(
                a::event_type::CHUNK_DROPPED,
                id,
                epoch,
                config_serial,
            );
            self.enqueue(
                instance,
                id,
                None,
                a::ChunkDroppedEvent {
                    header,
                    cookie: chunk.cookie,
                    error_class: a::error_class::DATA,
                    reserved: 0,
                },
            );
            return Ok(status::SUCCESS);
        }
        if inject == 2 {
            let Some(epoch) = epoch.checked_add(1) else {
                return Ok(status::LIMIT_EXCEEDED);
            };
            let header = self.header::<a::DecoderInterruptedEvent>(
                a::event_type::DECODER_INTERRUPTED,
                id,
                epoch,
                config_serial,
            );
            self.remove_unread(instance, id, false);
            let decoder = self.audio_decoders.get_mut(&id).unwrap();
            decoder.epoch = epoch;
            decoder.key_required = true;
            decoder.stalled = false;
            self.enqueue(
                instance,
                id,
                None,
                a::DecoderInterruptedEvent {
                    header,
                    reason: a::interruption_reason::SESSION_LOST,
                    reserved: 0,
                },
            );
            return Ok(status::SUCCESS);
        }
        if chunk.flags & a::chunk_flags::DECODE_ONLY == 0 {
            if self.audio_open(id) >= decoder.config.max_open_data {
                if !decoder.stalled {
                    self.audio_progress(id, true);
                }
                return Ok(status::WOULD_BLOCK);
            }
            if self.audio_data.len() >= MAX_AUDIO_DATA {
                return Ok(status::LIMIT_EXCEEDED);
            }
            let config = decoder.config;
            let Some(data) = self.id() else {
                return Ok(status::LIMIT_EXCEEDED);
            };
            let info = a::AudioDataInfo {
                timestamp: chunk.timestamp,
                duration: chunk.duration,
                cookie: chunk.cookie,
                flags: u32::from(chunk.flags & a::chunk_flags::HAS_DURATION != 0)
                    * a::audio_data_flags::HAS_DURATION,
                format: a::audio_sample_format::F32,
                sample_rate: config.sample_rate,
                channel_count: config.channel_count,
                frame_count: frames,
                reserved: 0,
            };
            let samples = (0..frames * info.channel_count)
                .flat_map(|index| {
                    (f32::from(seed.wrapping_add(index) as u8) / 128.0 - 1.0).to_le_bytes()
                })
                .collect();
            self.audio_data.insert(
                data,
                Arc::new(Data {
                    instance,
                    decoder: Some(id),
                    info,
                    samples,
                }),
            );
            self.unread_outputs.insert(data);
            let header = self.header::<a::AudioDataOutputEvent>(
                a::event_type::AUDIO_DATA_OUTPUT,
                id,
                epoch,
                config_serial,
            );
            self.enqueue(
                instance,
                id,
                Some(data),
                a::AudioDataOutputEvent {
                    header,
                    data,
                    reserved: 0,
                    info,
                },
            );
        }
        self.audio_decoders.get_mut(&id).unwrap().key_required = false;
        Ok(status::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::register;
    use wasmer::{Imports, Instance as WasmInstance, Module, Store};

    #[test]
    fn guest_null_sink_uses_manual_clock_and_reports_underruns() {
        let mut store = Store::default();
        let module = Module::new(&store, r#"(module
            (import "wasmer_media_v0" "wmediaCreateInstance" (func $create (param i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaInstanceCreateAudioOutput" (func $output (param i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaInstanceCreateAudioDecoder" (func $decoder (param i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioDecoderConfigure" (func $configure (param i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioDecoderDecode" (func $decode (param i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioDataCopyTo" (func $copy (param i32 i32 i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputWrite" (func $write (param i32 i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputWriteData" (func $writeData (param i32 i32 i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputGetPosition" (func $position (param i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputStart" (func $start (param i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputPause" (func $pause (param i32) (result i32)))
            (import "wasmer_media_v0" "wmediaAudioOutputDiscard" (func $discard (param i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaInstancePollEvents" (func $poll (param i32 i32 i32 i32) (result i32)))
            (import "wasmer_media_v0" "wmediaInstanceDestroy" (func $destroy (param i32)))
            (memory (export "memory") 1)
            (func (export "init") (result i32)
                i32.const 0 i32.const 16 call $create
                i32.const 1 i32.ne if unreachable end
                i32.const 16 i32.load i32.const 48 i32.const 20 call $output
                i32.const 1 i32.ne if unreachable end
                i32.const 16 i32.load i32.const 36 call $decoder
                i32.const 1 i32.ne if unreachable end
                i32.const 36 i32.load i32.const 96 i32.const 0 call $configure)
            (func (export "decode") (result i32)
                i32.const 36 i32.load i32.const 256 call $decode)
            (func (export "readData") (result i32)
                i32.const 32 i32.load i32.const 0 i32.const 4096 i32.const 192 i32.const 24 call $copy)
            (func (export "write") (param i32) (result i32)
                i32.const 20 i32.load i32.const 4096 local.get 0 i32.const 24 call $write)
            (func (export "writeData") (result i32)
                i32.const 20 i32.load i32.const 32 i32.load i32.const 0 i32.const 48 i32.const 24 call $writeData)
            (func (export "position") (result i32)
                i32.const 20 i32.load i32.const 160 call $position)
            (func (export "start") (result i32) i32.const 20 i32.load call $start)
            (func (export "pause") (result i32) i32.const 20 i32.load call $pause)
            (func (export "discard") (result i32)
                i32.const 20 i32.load i32.const 40 call $discard)
            (func (export "poll") (result i32)
                i32.const 16 i32.load i32.const 8192 i32.const 8192 i32.const 28 call $poll)
            (func (export "destroy") i32.const 16 i32.load call $destroy))"#).unwrap();
        let host = Arc::new(Headless::default());
        let mut imports = Imports::new();
        let registration = register(&mut store, &module, &mut imports, host.clone(), None)
            .unwrap()
            .unwrap();
        let instance = WasmInstance::new(&mut store, &module, &imports).unwrap();
        let memory = instance.exports.get_memory("memory").unwrap();
        registration.bind_memory(&mut store, memory.clone());

        let guest = Guest(memory.view(&store));
        guest
            .put(
                48,
                a::AudioOutputDescriptor {
                    buffer_frames: 128,
                    writable_threshold: 64,
                    ..Default::default()
                },
            )
            .unwrap();
        guest.put_bytes(384, AUDIO_CODEC).unwrap();
        guest
            .put(
                96,
                a::AudioDecoderConfig {
                    codec: a::StringView {
                        data: 384,
                        length: AUDIO_CODEC.len() as u32,
                    },
                    sample_rate: 24_000,
                    channel_count: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        guest
            .put(
                256,
                a::Chunk {
                    data: 304,
                    size: CHUNK_SIZE as u32,
                    flags: a::chunk_flags::KEY,
                    timestamp: 10,
                    cookie: 42,
                    ..Default::default()
                },
            )
            .unwrap();
        guest
            .put(304, [AUDIO_MAGIC, 48, 0, 0, 0, 128, 0, 0])
            .unwrap();

        let call0 = |store: &mut Store, name: &str| {
            let function = instance
                .exports
                .get_typed_function::<(), i32>(store, name)
                .unwrap();
            assert_eq!(function.call(store).unwrap() as u32, status::SUCCESS);
        };
        let position = |store: &mut Store| {
            call0(store, "position");
            Guest(memory.view(store))
                .get::<a::AudioPosition>(160)
                .unwrap()
        };
        let write = instance
            .exports
            .get_typed_function::<i32, i32>(&store, "write")
            .unwrap();

        call0(&mut store, "init");
        call0(&mut store, "decode");
        call0(&mut store, "poll");
        let guest = Guest(memory.view(&store));
        let state: a::EventHeader = guest.get(8192).unwrap();
        let config: a::DecoderConfiguredEvent = guest.get(8192 + state.size).unwrap();
        let decoded: a::AudioDataOutputEvent =
            guest.get(8192 + state.size + config.header.size).unwrap();
        assert_eq!(decoded.header.event_type, a::event_type::AUDIO_DATA_OUTPUT);
        assert_eq!(
            (
                decoded.info.frame_count,
                decoded.info.timestamp,
                decoded.info.cookie
            ),
            (48, 10, 42)
        );
        guest.put(32, decoded.data).unwrap();
        call0(&mut store, "readData");
        let guest = Guest(memory.view(&store));
        assert_eq!(guest.get::<u32>(4096).unwrap(), 0.0f32.to_bits());
        assert_eq!(guest.get::<u32>(4100).unwrap(), (1.0f32 / 128.0).to_bits());
        assert_eq!(write.call(&mut store, 160).unwrap() as u32, status::SUCCESS);
        assert_eq!(Guest(memory.view(&store)).get::<u32>(24).unwrap(), 128);
        host.advance(Duration::from_millis(1));
        let paused = position(&mut store);
        assert_eq!(paused.state, a::audio_output_state::PAUSED);
        assert_eq!(
            (
                paused.frames_written,
                paused.frames_played,
                paused.queued_frames
            ),
            (128, 0, 128)
        );
        call0(&mut store, "start");
        host.advance(Duration::from_micros(1500));
        let playing = position(&mut store);
        assert_eq!(playing.host_time, 2_500_000);
        assert_eq!((playing.frames_played, playing.queued_frames), (72, 56));
        call0(&mut store, "poll");
        let guest = Guest(memory.view(&store));
        let running: a::AudioOutputStateChangedEvent = guest.get(8192).unwrap();
        let writable: a::AudioOutputWritableEvent = guest.get(8192 + running.header.size).unwrap();
        assert_eq!(running.state, a::audio_output_state::RUNNING);
        assert_eq!(
            writable.header.event_type,
            a::event_type::AUDIO_OUTPUT_WRITABLE
        );
        assert_eq!(writable.free_frames, 72);

        call0(&mut store, "writeData");
        assert_eq!(Guest(memory.view(&store)).get::<u32>(24).unwrap(), 36);
        host.advance(Duration::from_millis(4));
        host.advance(Duration::from_millis(1));
        let underrun = position(&mut store);
        assert_eq!(
            (underrun.frames_written, underrun.frames_played),
            (200, 200)
        );
        assert_eq!(
            (underrun.underrun_frames, underrun.underrun_count),
            (112, 1)
        );

        assert_eq!(write.call(&mut store, 16).unwrap() as u32, status::SUCCESS);
        call0(&mut store, "pause");
        call0(&mut store, "discard");
        assert_eq!(Guest(memory.view(&store)).get::<u64>(40).unwrap(), 16);
        host.advance(Duration::from_secs(1));
        let discarded = position(&mut store);
        assert_eq!(
            (
                discarded.frames_written,
                discarded.frames_played,
                discarded.queued_frames
            ),
            (216, 200, 0)
        );
        assert_eq!(discarded.underrun_frames, 112);
        instance
            .exports
            .get_typed_function::<(), ()>(&store, "destroy")
            .unwrap()
            .call(&mut store)
            .unwrap();
        let state = host.state.lock().unwrap();
        assert!(
            state.audio_data.is_empty()
                && state.audio_outputs.is_empty()
                && state.audio_decoders.is_empty()
        );
    }
}
