import AVFoundation
import MediaToolbox

final class TapContext {
    let dsp: AudioDSP
    var interleaved = false
    var channelCount = 2
    var isFloat32 = true
    var integerBits = 0
    var integerScale: Float = 1
    var capacity = 0
    let table = UnsafeMutablePointer<UnsafeMutablePointer<Float>>.allocate(capacity: AudioDSP.maxChannels)
    var planes: [UnsafeMutablePointer<Float>] = []

    init(dsp: AudioDSP) {
        self.dsp = dsp
    }

    func allocate(frames: Int, channels: Int) {
        for plane in planes {
            plane.deallocate()
        }
        capacity = max(frames, 1)
        planes = (0..<min(channels, AudioDSP.maxChannels)).map { _ in
            UnsafeMutablePointer<Float>.allocate(capacity: capacity)
        }
    }

    var canProcess: Bool {
        isFloat32 || integerBits == 16 || integerBits == 32
    }

    func processInteger(_ buffers: UnsafeMutableAudioBufferListPointer, frames: Int, time: Double) {
        if integerBits == 16 {
            convert(Int16.self, buffers, frames: frames, time: time)
        } else if integerBits == 32 {
            convert(Int32.self, buffers, frames: frames, time: time)
        }
    }

    private func convert<T: FixedWidthInteger & SignedInteger>(
        _ type: T.Type,
        _ buffers: UnsafeMutableAudioBufferListPointer,
        frames: Int,
        time: Double
    ) {
        let inverse = 1 / integerScale
        let peak = integerScale - 1
        if interleaved {
            guard let first = buffers.first, let data = first.mData else { return }
            let channels = min(max(Int(first.mNumberChannels), 1), planes.count)
            let samples = data.assumingMemoryBound(to: T.self)
            let stride = Int(first.mNumberChannels)
            for channel in 0..<channels {
                let plane = planes[channel]
                for frame in 0..<frames {
                    plane[frame] = Float(samples[frame * stride + channel]) * inverse
                }
                table[channel] = plane
            }
            dsp.process(channels: table, channelCount: channels, frames: frames, time: time)
            for channel in 0..<channels {
                let plane = planes[channel]
                for frame in 0..<frames {
                    samples[frame * stride + channel] = T(max(-1, min(1, plane[frame])) * peak)
                }
            }
        } else {
            var used = 0
            for buffer in buffers where used < planes.count {
                if buffer.mData != nil {
                    let plane = planes[used]
                    let samples = buffer.mData!.assumingMemoryBound(to: T.self)
                    for frame in 0..<frames {
                        plane[frame] = Float(samples[frame]) * inverse
                    }
                    table[used] = plane
                    used += 1
                }
            }
            dsp.process(channels: table, channelCount: used, frames: frames, time: time)
            used = 0
            for buffer in buffers where used < planes.count {
                if buffer.mData != nil {
                    let plane = planes[used]
                    let samples = buffer.mData!.assumingMemoryBound(to: T.self)
                    for frame in 0..<frames {
                        samples[frame] = T(max(-1, min(1, plane[frame])) * peak)
                    }
                    used += 1
                }
            }
        }
    }

    deinit {
        for plane in planes {
            plane.deallocate()
        }
        table.deallocate()
    }
}

enum AudioTap {
    @MainActor
    static func attach(to item: AVPlayerItem, dsp: AudioDSP) async {
        guard let tap = make(dsp: dsp) else { return }
        guard let track = try? await item.asset.loadTracks(withMediaType: .audio).first else { return }
        let parameters = AVMutableAudioMixInputParameters(track: track)
        parameters.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [parameters]
        item.audioMix = mix
    }

    private static func make(dsp: AudioDSP) -> MTAudioProcessingTap? {
        let context = TapContext(dsp: dsp)
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: Unmanaged.passRetained(context).toOpaque(),
            init: { _, clientInfo, storageOut in
                storageOut.pointee = clientInfo
            },
            finalize: { tap in
                Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).release()
            },
            prepare: { tap, maxFrames, format in
                let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
                let description = format.pointee
                context.interleaved = description.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0
                context.channelCount = Int(description.mChannelsPerFrame)
                context.isFloat32 = description.mFormatFlags & kAudioFormatFlagIsFloat != 0 && description.mBitsPerChannel == 32
                let isInteger = description.mFormatFlags & kAudioFormatFlagIsSignedInteger != 0
                    && description.mFormatFlags & kAudioFormatFlagIsFloat == 0
                context.integerBits = isInteger ? Int(description.mBitsPerChannel) : 0
                let fraction = Int((description.mFormatFlags & kLinearPCMFormatFlagsSampleFractionMask) >> UInt32(kLinearPCMFormatFlagsSampleFractionShift))
                context.integerScale = fraction > 0 ? Float(1 << fraction) : Float(UInt64(1) << UInt64(max(description.mBitsPerChannel, 1) - 1))
                context.allocate(frames: Int(maxFrames), channels: context.channelCount)
                context.dsp.prepare(sampleRate: description.mSampleRate, isFloat32: context.canProcess)
            },
            unprepare: { _ in },
            process: { tap, frames, _, bufferList, framesOut, flagsOut in
                var range = CMTimeRange.invalid
                let status = MTAudioProcessingTapGetSourceAudio(tap, frames, bufferList, flagsOut, &range, framesOut)
                guard status == noErr else { return }
                let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
                guard context.canProcess else { return }
                let buffers = UnsafeMutableAudioBufferListPointer(bufferList)
                let count = min(Int(framesOut.pointee), context.capacity)
                let time = range.start.isNumeric ? range.start.seconds : -1
                if !context.isFloat32 {
                    context.processInteger(buffers, frames: count, time: time)
                    return
                }
                if context.interleaved {
                    guard let first = buffers.first, let data = first.mData else { return }
                    let channels = min(max(Int(first.mNumberChannels), 1), context.planes.count)
                    let interleaved = data.assumingMemoryBound(to: Float.self)
                    for channel in 0..<channels {
                        let plane = context.planes[channel]
                        for frame in 0..<count {
                            plane[frame] = interleaved[frame * channels + channel]
                        }
                        context.table[channel] = plane
                    }
                    context.dsp.process(channels: context.table, channelCount: channels, frames: count, time: time)
                    for channel in 0..<channels {
                        let plane = context.planes[channel]
                        for frame in 0..<count {
                            interleaved[frame * channels + channel] = plane[frame]
                        }
                    }
                } else {
                    var used = 0
                    for buffer in buffers where used < AudioDSP.maxChannels {
                        if let data = buffer.mData {
                            context.table[used] = data.assumingMemoryBound(to: Float.self)
                            used += 1
                        }
                    }
                    context.dsp.process(channels: context.table, channelCount: used, frames: count, time: time)
                }
            }
        )
        var tap: MTAudioProcessingTap?
        let status = MTAudioProcessingTapCreate(
            kCFAllocatorDefault,
            &callbacks,
            kMTAudioProcessingTapCreationFlag_PostEffects,
            &tap
        )
        guard status == noErr, let tap else { return nil }
        return tap
    }
}
