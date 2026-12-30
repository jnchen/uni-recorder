import Foundation
import Speech
import AVFoundation

// Records until stdin closes or SIGTERM, then prints one transcript line.
// Build: swiftc -O macos/SpeechNote.swift -o speech-note

let recognizer = SFSpeechRecognizer()
guard let recognizer, recognizer.isAvailable else {
    fputs("speech recognizer unavailable\n", stderr)
    exit(2)
}

let semaphore = DispatchSemaphore(value: 0)
var finished = false

SFSpeechRecognizer.requestAuthorization { status in
    guard status == .authorized else {
        fputs("speech permission not granted\n", stderr)
        exit(3)
    }
    let engine = AVAudioEngine()
    let request = SFSpeechAudioBufferRecognitionRequest()
    request.shouldReportPartialResults = true
    let input = engine.inputNode
    let format = input.outputFormat(forBus: 0)
    input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
        request.append(buffer)
    }
    do {
        try engine.start()
    } catch {
        fputs("audio engine failed: \(error)\n", stderr)
        exit(4)
    }
    recognizer.recognitionTask(with: request) { result, error in
        if let result, result.isFinal {
            print(result.bestTranscription.formattedString)
            finished = true
            semaphore.signal()
        } else if error != nil {
            semaphore.signal()
        }
    }
    signal(SIGTERM) { _ in
        request.endAudio()
        engine.stop()
    }
    // Parent kills the process after the annotation pause; also stop on EOF.
    DispatchQueue.global().async {
        _ = readLine()
        request.endAudio()
        engine.stop()
    }
}

semaphore.wait()
if !finished {
    exit(0)
}
