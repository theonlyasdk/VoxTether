package com.asdk.voxtether

import android.annotation.SuppressLint
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.AudioRecordingConfiguration
import android.os.SystemClock
import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.max

internal data class Capture(
    val record: AudioRecord,
    val info: JSONObject,
    val rate: Int,
    val channels: Int,
    val encoding: Int,
) : AutoCloseable {
    val bytesPerSample = when (encoding) {
        AudioFormat.ENCODING_PCM_24BIT_PACKED -> 3
        AudioFormat.ENCODING_PCM_32BIT, AudioFormat.ENCODING_PCM_FLOAT -> 4
        else -> 2
    }
    val frameBytes = channels * bytesPerSample

    fun level(data: ByteArray, count: Int): Float {
        val input = ByteBuffer.wrap(data, 0, count).order(ByteOrder.LITTLE_ENDIAN)
        var peak = 0f
        while (input.remaining() >= bytesPerSample) {
            val sample = when (encoding) {
                AudioFormat.ENCODING_PCM_FLOAT -> input.float
                AudioFormat.ENCODING_PCM_32BIT -> input.int / 2147483648f
                AudioFormat.ENCODING_PCM_24BIT_PACKED -> {
                    val low = input.get().toInt() and 0xff
                    val middle = input.get().toInt() and 0xff
                    val high = input.get().toInt()
                    ((high shl 16) or (middle shl 8) or low) / 8388608f
                }
                else -> input.short / 32768f
            }
            if (sample.isFinite()) peak = max(peak, abs(sample))
        }
        return peak.coerceIn(0f, 1f)
    }

    override fun close() {
        runCatching { record.stop() }
        record.release()
    }

    fun updateDeviceDetails(configuration: AudioRecordingConfiguration) {
        info.put("device_rate", configuration.format.sampleRate)
        info.put("device_channels", configuration.format.channelCount)
        info.put("device_encoding", sampleName(configuration.format.encoding) ?: JSONObject.NULL)
        info.put("effects", configuration.effects.joinToString(", ") { it.name })
    }
}

internal fun AudioManager.inputDevice(id: Int): AudioDeviceInfo? {
    val devices = getDevices(AudioManager.GET_DEVICES_INPUTS)
    return if (id == 0) devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_MIC }
    else devices.firstOrNull { it.id == id }
}

@SuppressLint("MissingPermission")
internal fun openCapture(manager: AudioManager, profile: String, mono: Boolean, deviceId: Int): Capture {
    val raw = manager.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED) == "true"
    val sources = buildList {
        if (raw) add(MediaRecorder.AudioSource.UNPROCESSED to "Unprocessed")
        add(MediaRecorder.AudioSource.VOICE_RECOGNITION to "Voice recognition")
        add(MediaRecorder.AudioSource.MIC to "Microphone")
    }
    val preferred = manager.inputDevice(deviceId)
    check(deviceId == 0 || preferred != null) { "Selected microphone is unavailable" }

    fun tryFormat(source: Int, rate: Int, channels: Int, encoding: Int): AudioRecord? {
        val mask = if (channels == 1) AudioFormat.CHANNEL_IN_MONO else AudioFormat.CHANNEL_IN_STEREO
        val minimum = AudioRecord.getMinBufferSize(rate, mask, encoding)
        val sampleBytes = if (encoding == AudioFormat.ENCODING_PCM_16BIT) 2 else 4
        val bufferSize = max(minimum * 2, rate * channels * sampleBytes / 10)
        var recorder: AudioRecord? = null
        return try {
            val format = AudioFormat.Builder().setSampleRate(rate).setEncoding(encoding)
            if (channels <= 2) format.setChannelMask(mask) else format.setChannelIndexMask((1 shl channels) - 1)
            recorder = AudioRecord.Builder().setAudioSource(source)
                .setAudioFormat(format.build())
                .setBufferSizeInBytes(bufferSize - bufferSize % (channels * if (encoding == AudioFormat.ENCODING_PCM_24BIT_PACKED) 3 else sampleBytes)).build()
            check(recorder.state == AudioRecord.STATE_INITIALIZED)
            if (preferred != null) check(recorder.setPreferredDevice(preferred) || deviceId == 0)
            recorder.startRecording()
            check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            recorder
        } catch (_: Exception) {
            recorder?.release()
            null
        }
    }

    for ((source, label) in sources) {
        val initial = tryFormat(source, 48000, 1, AudioFormat.ENCODING_PCM_16BIT)
            ?: tryFormat(source, 44100, 1, AudioFormat.ENCODING_PCM_16BIT)
            ?: continue
        val native = awaitConfiguration(initial, manager)?.format
        val routed = initial.routedDevice
        val rates = (routed?.sampleRates?.toList().orEmpty() + listOfNotNull(native?.sampleRate))
            .filter { it in 8000..192000 }.distinct().sortedDescending()
        val selectedRate = when (profile) {
            "Data saver" -> rates.firstOrNull { it <= 24000 }
            "Balanced" -> rates.firstOrNull { it <= 48000 }
            else -> rates.firstOrNull()
        } ?: native?.sampleRate ?: initial.sampleRate
        val availableChannels = (routed?.channelCounts?.toList().orEmpty() + listOfNotNull(native?.channelCount) + 1)
            .filter { it in 1..8 }.distinct().sortedDescending()
        val channels = when {
            mono || profile == "Data saver" -> listOf(1)
            profile == "Balanced" -> availableChannels.filter { it <= 2 }
            else -> availableChannels
        }
        val advertised = routed?.encodings?.toSet().orEmpty() + listOfNotNull(native?.encoding)
        val encodings = if (profile == "Maximum") listOf(
            AudioFormat.ENCODING_PCM_32BIT, AudioFormat.ENCODING_PCM_FLOAT, AudioFormat.ENCODING_PCM_24BIT_PACKED
        ).filter { it in advertised } + AudioFormat.ENCODING_PCM_16BIT else listOf(AudioFormat.ENCODING_PCM_16BIT)
        initial.release()
        val candidates = buildList {
            for (rate in listOfNotNull(selectedRate, native?.sampleRate, 48000, 44100).distinct()) {
                for (count in channels) for (encoding in encodings) add(Triple(rate, count, encoding))
            }
        }
        var fallback: Triple<Int, Int, Int>? = null
        for ((rate, mask, encoding) in candidates) {
            val recorder = tryFormat(source, rate, mask, encoding) ?: continue
            val configuration = awaitConfiguration(recorder, manager)
            val deviceFormat = configuration?.format
            val client = recorder.format
            val routedDevice = recorder.routedDevice
            val verifiedNative = deviceFormat != null && deviceFormat.sampleRate == client.sampleRate &&
                deviceFormat.encoding == client.encoding && deviceFormat.channelCount >= client.channelCount
            val use = (verifiedNative || candidates.size == 1) &&
                (deviceId == 0 || routedDevice?.id == deviceId)
            if (use) return captureDetails(recorder, configuration, label, raw, profile, mono)
            if ((deviceId == 0 || routedDevice?.id == deviceId) &&
                (fallback == null || (deviceFormat?.sampleRate == client.sampleRate &&
                    deviceFormat.encoding == client.encoding))) {
                fallback = Triple(rate, mask, encoding)
            }
            recorder.release()
        }
        fallback?.let { (rate, mask, encoding) ->
            tryFormat(source, rate, mask, encoding)?.let {
                return captureDetails(it, awaitConfiguration(it, manager), label, raw, profile, mono)
            }
        }
    }
    error("Android could not open this microphone")
}

internal fun currentConfiguration(record: AudioRecord, manager: AudioManager): AudioRecordingConfiguration? =
    record.activeRecordingConfiguration ?: manager.activeRecordingConfigurations.firstOrNull {
        it.clientAudioSessionId == record.audioSessionId
    }

private fun awaitConfiguration(record: AudioRecord, manager: AudioManager): AudioRecordingConfiguration? {
    repeat(10) {
        currentConfiguration(record, manager)?.let { return it }
        SystemClock.sleep(18)
    }
    return currentConfiguration(record, manager)
}

private fun captureDetails(
    record: AudioRecord, active: AudioRecordingConfiguration?, source: String, raw: Boolean, profile: String, mono: Boolean,
): Capture {
    val client = record.format
    val device = active?.format
    val type = checkNotNull(sampleName(client.encoding))
    val info = JSONObject().apply {
        put("rate", client.sampleRate)
        put("channels", client.channelCount)
        put("sample", type)
        put("source", source)
        put("raw", raw)
        put("route", record.routedDevice?.productName?.toString() ?: "Android default")
        put("profile", profile)
        put("mono_playout", mono)
        put("device_rate", device?.sampleRate ?: JSONObject.NULL)
        put("device_channels", device?.channelCount ?: JSONObject.NULL)
        put("device_encoding", sampleName(device?.encoding) ?: JSONObject.NULL)
        put("effects", active?.effects?.map { it.name }?.joinToString(", ") ?: "")
    }
    return Capture(record, info, client.sampleRate, client.channelCount, client.encoding)
}

private fun sampleName(encoding: Int?): String? = when (encoding) {
    AudioFormat.ENCODING_PCM_16BIT -> "s16"
    AudioFormat.ENCODING_PCM_24BIT_PACKED -> "s24"
    AudioFormat.ENCODING_PCM_32BIT -> "s32"
    AudioFormat.ENCODING_PCM_FLOAT -> "f32"
    else -> null
}
