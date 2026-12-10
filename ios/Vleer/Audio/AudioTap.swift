import AVFoundation
import MediaToolbox

final class TapContext {
    let dsp: AudioDSP
    var interleaved = false
    var channelCount = 2
    var isFloat32 = true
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
                context.allocate(frames: Int(maxFrames), channels: context.channelCount)
                context.dsp.prepare(sampleRate: description.mSampleRate, isFloat32: context.isFloat32)
            },
            unprepare: { _ in },
            process: { tap, frames, _, bufferList, framesOut, flagsOut in
                let status = MTAudioProcessingTapGetSourceAudio(tap, frames, bufferList, flagsOut, nil, framesOut)
                guard status == noErr else { return }
                let context = Unmanaged<TapContext>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
                guard context.isFloat32 else { return }
                let buffers = UnsafeMutableAudioBufferListPointer(bufferList)
                let count = min(Int(framesOut.pointee), context.capacity)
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
                    context.dsp.process(channels: context.table, channelCount: channels, frames: count)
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
                    context.dsp.process(channels: context.table, channelCount: used, frames: count)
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
