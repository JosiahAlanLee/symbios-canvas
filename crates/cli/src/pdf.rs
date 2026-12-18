//! A PDF of pictures, one a page, for `canvas export --pages --pdf` (canvas #57): put together on the command line's
//! side, as the plan has it, and with no tool the machine may lack, as each page's picture is a PNG the canvas wrote.
//!
//! The canvas writes a snapshot as an 8-bit RGB PNG, not interlaced ([`Png::read`] takes no other), and such a PNG's
//! compressed data is what a PDF's image takes as it is: zlib with the PNG's own filter a row, which the PDF's
//! `/FlateDecode` with `/Predictor 15` reads. So each picture goes into its page without being decoded, every pixel as
//! it was, and the file is written in one pass, its parts' places counted as they go ([`write()`]). A page is as large
//! as its picture shown at 96 pixels an inch: 0.75 points a pixel, so that a picture of 1280x720 pixels is a page of
//! 960x540 points, 13.33 by 7.5 inches, the size of a widescreen slide.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use symbios_canvas_protocol::{Code, Failure};

/// The points of a page for each pixel of its picture: 72 points an inch, 96 pixels.
const POINTS_A_PIXEL: f64 = 0.75;

/// The eight bytes every PNG begins with.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// One page's picture: its size in pixels and its compressed rows, as its PNG held them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Png {
    width: u32,
    height: u32,
    /// The data of its `IDAT` chunks, one after another: a zlib stream of filtered rows.
    data: Vec<u8>,
}

impl Png {
    /// The picture in `bytes`, a PNG of 8 bits a channel, RGB, not interlaced, as the canvas writes a snapshot; why
    /// not, for any other.
    fn read(bytes: &[u8]) -> Result<Self, String> {
        let rest = bytes
            .strip_prefix(&SIGNATURE)
            .ok_or("it is not a PNG: it lacks the PNG signature")?;
        let mut rest = rest;
        let mut header = None;
        let mut data = Vec::new();
        loop {
            let (length, kind) = match rest {
                [a, b, c, d, e, f, g, h, ..] => (
                    u32::from_be_bytes([*a, *b, *c, *d]) as usize,
                    [*e, *f, *g, *h],
                ),
                _ => return Err("it ends inside a chunk's header".to_owned()),
            };
            let body = rest.get(8..8 + length).ok_or("it ends inside a chunk")?;
            rest = rest
                .get(8 + length + 4..)
                .ok_or("it ends inside a chunk's check")?;
            match &kind {
                b"IHDR" => header = Some(body.to_vec()),
                b"IDAT" => data.extend_from_slice(body),
                b"IEND" => break,
                _ => {}
            }
        }
        let header = header.ok_or("it has no header chunk")?;
        let [
            w0,
            w1,
            w2,
            w3,
            h0,
            h1,
            h2,
            h3,
            depth,
            colour,
            compression,
            filter,
            interlace,
        ] = header[..]
        else {
            return Err("its header chunk is not 13 bytes".to_owned());
        };
        if (depth, colour, compression, filter, interlace) != (8, 2, 0, 0, 0) {
            return Err(format!(
                "it is not an 8-bit RGB PNG that is not interlaced, as the canvas writes one: depth {depth}, colour \
                 type {colour}, interlace {interlace}"
            ));
        }
        let (width, height) = (
            u32::from_be_bytes([w0, w1, w2, w3]),
            u32::from_be_bytes([h0, h1, h2, h3]),
        );
        if width == 0 || height == 0 || data.is_empty() {
            return Err("it holds no picture".to_owned());
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }
}

/// Writes a PDF to `out` with a page for each of `pictures`, in their order, each a PNG the canvas wrote: through a
/// file beside it, which takes its place once whole, so that a reader never sees half of one. A picture that does not
/// read is [`Code::BadContent`] at its file, and nothing is written.
pub fn write(pictures: &[PathBuf], out: &Path) -> Result<(), Failure> {
    let mut read = Vec::with_capacity(pictures.len());
    for path in pictures {
        let bytes = fs::read(path).map_err(|error| {
            Failure::new(
                Code::Io,
                format!("cannot read {} for the PDF: {error}", path.display()),
                "export again: the pages are written before the PDF",
            )
        })?;
        let png = Png::read(&bytes).map_err(|why| {
            Failure::new(
                Code::BadContent,
                format!("{} cannot go into the PDF: {why}", path.display()),
                "export the pages again with this command line, so that each is a PNG the canvas wrote",
            )
        })?;
        read.push(png);
    }
    let name = out
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let beside = out.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let written = File::create(&beside)
        .and_then(|file| {
            let mut file = BufWriter::new(file);
            pdf(&read, &mut file)?;
            file.into_inner().map_err(io::Error::from)?.sync_all()
        })
        .and_then(|()| fs::rename(&beside, out));
    if written.is_err() {
        // INTENTIONAL: the file beside may never have been made; then there is nothing to clear away.
        let _ = fs::remove_file(&beside);
    }
    written.map_err(|error| {
        Failure::new(
            Code::Io,
            format!("could not write the PDF to {}: {error}", out.display()),
            "name a file in a directory that can be written to; the pages are there already",
        )
    })
}

/// Counts the bytes written through it, so that each object's place in the file is known as it is written.
struct Counted<'w> {
    to: &'w mut dyn Write,
    written: usize,
}

impl Write for Counted<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let wrote = self.to.write(bytes)?;
        self.written += wrote;
        Ok(wrote)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// A number of points as a PDF writes one: a whole number without a point, else two places.
fn points(pixels: u32) -> String {
    let points = f64::from(pixels) * POINTS_A_PIXEL;
    if points.fract() == 0.0 {
        format!("{points:.0}")
    } else {
        format!("{points:.2}")
    }
}

/// Writes the PDF of `pages` to `to`: the catalog, the page tree, and for each page its page, its picture and the
/// stream that draws the picture across it; then the table of each object's place, and the trailer.
fn pdf(pages: &[Png], to: &mut dyn Write) -> io::Result<()> {
    let mut out = Counted { to, written: 0 };
    // Objects 1 and 2 are the catalog and the page tree; page `k` is object 3 + 3k, its picture the next, and the
    // stream that draws it the one after.
    let count = 2 + 3 * pages.len();
    let mut places = Vec::with_capacity(count);
    out.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
    places.push(out.written);
    out.write_all(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")?;
    places.push(out.written);
    let kids: Vec<String> = (0..pages.len())
        .map(|page| format!("{} 0 R", 3 + 3 * page))
        .collect();
    write!(
        out,
        "2 0 obj\n<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n",
        kids.join(" "),
        pages.len()
    )?;
    for (page, png) in pages.iter().enumerate() {
        let (object, picture, drawn) = (3 + 3 * page, 4 + 3 * page, 5 + 3 * page);
        let (width, height) = (points(png.width), points(png.height));
        places.push(out.written);
        write!(
            out,
            "{object} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << \
             /Picture {picture} 0 R >> >> /Contents {drawn} 0 R >>\nendobj\n"
        )?;
        places.push(out.written);
        write!(
            out,
            "{picture} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 /BitsPerComponent 8 \
             /Columns {w} >> /Length {length} >>\nstream\n",
            w = png.width,
            h = png.height,
            length = png.data.len()
        )?;
        out.write_all(&png.data)?;
        out.write_all(b"\nendstream\nendobj\n")?;
        let drawing = format!("q {width} 0 0 {height} 0 0 cm /Picture Do Q");
        places.push(out.written);
        write!(
            out,
            "{drawn} 0 obj\n<< /Length {} >>\nstream\n{drawing}\nendstream\nendobj\n",
            drawing.len()
        )?;
    }
    let table = out.written;
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", count + 1)?;
    for place in &places {
        // An entry is 20 bytes: its space before the line feed is one of them.
        writeln!(out, "{place:010} 00000 n ")?;
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        count + 1
    )?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;

    /// A PNG of `width` by `height` pixels, 8-bit RGB, of one `IDAT` holding `data`, with chunk checks of 0, which
    /// [`Png::read`] does not read.
    fn png(width: u32, height: u32, colour: u8, data: &[u8]) -> Vec<u8> {
        let mut bytes = SIGNATURE.to_vec();
        let mut chunk = |kind: &[u8; 4], body: &[u8]| {
            bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(body);
            bytes.extend_from_slice(&[0; 4]);
        };
        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, colour, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"tEXt", b"Software\0canvas");
        chunk(b"IDAT", &data[..1]);
        chunk(b"IDAT", &data[1..]);
        chunk(b"IEND", b"");
        bytes
    }

    #[test]
    fn a_png_the_canvas_writes_reads_as_its_size_and_its_data_chunks_joined() {
        let read = Png::read(&png(1280, 720, 2, b"zlib data")).unwrap();
        assert_eq!((read.width, read.height), (1280, 720));
        assert_eq!(read.data, b"zlib data");
    }

    #[test]
    fn a_png_of_another_shape_or_a_file_that_is_none_is_refused_with_why() {
        let rgba = Png::read(&png(4, 4, 6, b"zlib data")).unwrap_err();
        assert!(rgba.contains("colour type 6"), "{rgba}");
        assert!(Png::read(b"GIF89a").unwrap_err().contains("signature"));
        let whole = png(4, 4, 2, b"zlib data");
        let cut = Png::read(&whole[..whole.len() - 14]).unwrap_err();
        assert!(cut.contains("ends inside"), "{cut}");
    }

    #[test]
    fn a_page_is_as_large_as_its_picture_at_96_pixels_an_inch() {
        assert_eq!(points(1280), "960");
        assert_eq!(points(720), "540");
        assert_eq!(points(1001), "750.75");
        assert_eq!(points(3), "2.25");
    }

    #[test]
    fn the_pdf_has_a_page_a_picture_and_a_table_that_finds_each_object_where_it_is() {
        let pages = [
            Png::read(&png(1280, 720, 2, b"first page")).unwrap(),
            Png::read(&png(640, 480, 2, b"second")).unwrap(),
        ];
        let mut written = Vec::new();
        pdf(&pages, &mut written).unwrap();
        let text = String::from_utf8_lossy(&written);
        assert!(text.starts_with("%PDF-1.4\n"));
        assert!(text.ends_with("%%EOF\n"));
        assert!(text.contains("/Kids [3 0 R 6 0 R] /Count 2"));
        assert!(text.contains("/MediaBox [0 0 960 540]"));
        assert!(text.contains("/MediaBox [0 0 480 360]"));
        assert!(text.contains("/Width 1280 /Height 720"));
        assert!(text.contains("/Columns 640 >> /Length 6 >>\nstream\nsecond\nendstream"));
        assert!(text.contains("q 960 0 0 540 0 0 cm /Picture Do Q"));

        // The table: where it starts, as `startxref` says, and each object found at the place it gives, in bytes, as
        // the second line's binary comment is no UTF-8.
        let start: usize = text
            .rsplit("startxref\n")
            .next()
            .and_then(|rest| rest.lines().next())
            .unwrap()
            .parse()
            .unwrap();
        let table = std::str::from_utf8(&written[start..]).unwrap();
        assert!(table.starts_with("xref\n0 9\n0000000000 65535 f \n"));
        let places: Vec<usize> = table
            .lines()
            .skip(3)
            .take(8)
            .map(|line| {
                assert_eq!(
                    line.len(),
                    19,
                    "each entry 20 bytes with its line end: {line:?}"
                );
                line[..10].parse().unwrap()
            })
            .collect();
        for (object, place) in (1..).zip(places) {
            assert!(
                written[place..].starts_with(format!("{object} 0 obj\n").as_bytes()),
                "object {object} at {place}"
            );
        }
        assert!(table.contains("trailer\n<< /Size 9 /Root 1 0 R >>"));
    }

    #[test]
    fn a_pdf_is_written_whole_or_not_at_all() {
        let dir = TestDir::new("pdf-whole");
        let (good, bad, out) = (dir.join("a.png"), dir.join("b.png"), dir.join("deck.pdf"));
        fs::write(&good, png(4, 2, 2, b"rows")).unwrap();
        fs::write(&bad, b"no png").unwrap();

        let refused = write(&[good.clone(), bad.clone()], &out).unwrap_err();
        assert_eq!(refused.code, Code::BadContent);
        assert!(refused.message.contains("b.png"), "{}", refused.message);
        assert!(!out.exists());

        write(&[good.clone(), good], &out).unwrap();
        let written = fs::read(&out).unwrap();
        assert!(written.starts_with(b"%PDF-1.4\n"));
        let left: Vec<String> = fs::read_dir(&*dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".part"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
