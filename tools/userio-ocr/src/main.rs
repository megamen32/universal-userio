use oar_ocr::{core::config::{OrtExecutionProvider, OrtSessionConfig}, oarocr::OAROCRBuilder};
use std::{io::{self, Read}, path::Path};

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).filter(|v| *v > 0).unwrap_or(default)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let models = std::env::args().nth(1).ok_or("missing model directory")?;
    let model = |name: &str| Path::new(&models).join(name).to_string_lossy().into_owned();
    let max_input = setting("USERIO_OCR_MAX_INPUT_BYTES", 64 * 1024 * 1024);
    let mut bytes = Vec::new();
    io::stdin().lock().take((max_input + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.is_empty() { return Err("USERIO_OCR_MAX_INPUT_BYTES must allow a non-empty input".into()); }
    if bytes.len() > max_input { return Err(format!("OCR input exceeds USERIO_OCR_MAX_INPUT_BYTES={max_input}; change USERIO_OCR_MAX_INPUT_BYTES").into()); }
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    let max_dimension = setting("USERIO_OCR_MAX_DIMENSION", 16384);
    limits.max_image_width = Some(max_dimension as u32);
    limits.max_image_height = Some(max_dimension as u32);
    limits.max_alloc = Some(setting("USERIO_OCR_MAX_ALLOC_BYTES", 1024 * 1024 * 1024) as u64);
    reader.limits(limits);
    let image = reader.decode()?.to_rgb8();
    let session = OrtSessionConfig::new().with_intra_threads(1).with_inter_threads(1)
        .with_parallel_execution(false).with_execution_providers(vec![OrtExecutionProvider::CPU]);
    let ocr = OAROCRBuilder::new(model("pp-ocrv6_tiny_det.onnx"), model("eslav_pp-ocrv5_mobile_rec.onnx"), model("ppocrv5_eslav_dict.txt"))
        .ort_session(session).image_batch_size(1).region_batch_size(1).build()?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
    let mut remaining = setting("USERIO_OCR_MAX_OUTPUT_CHARS", 64_000);
    for page in pool.install(|| ocr.predict(vec![image]))? {
        for region in page.text_regions {
            if let Some(text) = region.text {
                let line: String = text.trim().chars().take(remaining).collect();
                remaining = remaining.saturating_sub(line.chars().count());
                if !line.is_empty() { println!("{line}"); }
                if remaining == 0 { return Ok(()); }
            }
        }
    }
    Ok(())
}
