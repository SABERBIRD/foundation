//! What a speech model must do for the decoder: read a window's spectrogram, then give the next-token
//! scores for a growing list of tokens. The ONNX engine runs Whisper-type models; tests use stand-ins.

/// A Whisper-type speech recogniser.
pub trait SpeechEngine {
    /// The name results are kept under.
    fn name(&self) -> &str;
    /// Rows of the spectrogram the model reads (80, or 128 for large-v3 models).
    fn n_mels(&self) -> usize;
    /// Read one window's spectrogram (`n_mels` rows of [`crate::mel::FRAMES`]); what follows decodes it.
    fn encode(&mut self, mel: &[f32]) -> Result<(), String>;
    /// The scores over the vocabulary after each of `tokens[from..]`, given all of `tokens`. The first
    /// `from` tokens are the ones given in earlier calls since [`SpeechEngine::encode`]; `from` 0 starts
    /// over.
    fn logits(&mut self, tokens: &[u32], from: usize) -> Result<Vec<Vec<f32>>, String>;
}
