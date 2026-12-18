//! EPUB 3 with the same files and structure as the Python original (which used EbookLib):
//! mimetype, container.xml, content.opf, images, stylesheet, the chapter, toc.ncx and nav.xhtml.

use std::collections::HashMap;
use std::io::{Cursor, Write};

use crate::dom::Dom;
use crate::karakeep::FeedItem;
use crate::sanitize::sanitize_article;
use crate::text::{clean_text, py_strip, same_text, xhtml_attr, xml_attr, xml_text};
use crate::time::{Micros, civil, iso_seconds};

pub fn image_ext(media_type: &str) -> Option<&'static str> {
    match media_type {
        "image/jpeg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/gif" => Some(".gif"),
        _ => None,
    }
}

/// A fetched image and the URL it was fetched from (may be empty).
#[derive(Clone, Debug)]
pub struct SourceImage {
    pub data: Vec<u8>,
    pub media_type: String,
    pub source: String,
}

#[derive(Debug)]
pub struct EpubImage<'a> {
    pub uid: String,
    pub path: String,
    pub media_type: &'a str,
    pub data: &'a [u8],
    pub sources: Vec<&'a str>,
}

/// `_epub_images`: filter types and drop duplicates (same type, same first 64 bytes and same
/// length). Unlike the original, a duplicate's URL is added to the image that is kept, so the
/// article can show it.
pub fn epub_images(images: &[SourceImage]) -> Vec<EpubImage<'_>> {
    let mut out: Vec<EpubImage> = Vec::new();
    let mut seen: HashMap<(&str, &[u8], usize), usize> = HashMap::new();
    for im in images {
        let Some(ext) = image_ext(&im.media_type) else { continue };
        let key = (im.media_type.as_str(), &im.data[..im.data.len().min(64)], im.data.len());
        if let Some(&prev) = seen.get(&key) {
            if !im.source.is_empty() {
                out[prev].sources.push(&im.source);
            }
            continue;
        }
        let i = out.len() + 1;
        seen.insert(key, out.len());
        out.push(EpubImage {
            uid: format!("image-{i}"),
            path: format!("images/image-{i}{ext}"),
            media_type: &im.media_type,
            data: &im.data,
            sources: if im.source.is_empty() { vec![] } else { vec![&im.source] },
        });
    }
    out
}

pub const BOOK_CSS: &str = "body { font-family: serif; line-height: 1.45; padding: 0 1em; }\n\
h1, h2, h3, h4, h5, h6 { font-family: sans-serif; line-height: 1.2; margin-top: 1.2em; margin-bottom: 0.6em; font-weight: bold; }\n\
h1 { font-size: 1.75em; border-bottom: 1px solid #ddd; padding-bottom: 0.3em; }\n\
h2 { font-size: 1.5em; }\n\
h3 { font-size: 1.25em; }\n\
strong, b { font-weight: bold; }\n\
em, i { font-style: italic; }\n\
img { max-width: 100%; height: auto; display: block; margin: 1em auto; }\n\
figure { margin: 1em 0; text-align: center; }\n\
blockquote { border-left: 3px solid #ccc; margin: 1em 0; padding-left: 1em; font-style: italic; }\n\
pre { background: #f4f4f4; padding: 1em; overflow-x: auto; font-family: monospace; }\n\
code { font-family: monospace; background: #f4f4f4; padding: 0.1em 0.3em; border-radius: 3px; }\n\
a { color: #0056b3; text-decoration: none; }\n\
a:hover { text-decoration: underline; }\n\
hr { border: 0; border-top: 1px solid #ddd; margin: 2em 0; }\n";

const CONTAINER_XML: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>
<container xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" version=\"1.0\">
  <rootfiles>
    <rootfile media-type=\"application/oebps-package+xml\" full-path=\"EPUB/content.opf\"/>
  </rootfiles>
</container>
";

/// `uuid.uuid5(uuid.NAMESPACE_URL, name)`.
pub fn uuid5_url(name: &str) -> String {
    const NS: [u8; 16] =
        [0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8];
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
    ctx.update(&NS);
    ctx.update(name.as_bytes());
    let d = ctx.finish();
    let mut u = [0u8; 16];
    u.copy_from_slice(&d.as_ref()[..16]);
    u[6] = (u[6] & 0x0f) | 0x50;
    u[8] = (u[8] & 0x3f) | 0x80;
    let h: String = u.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// `render_epub`. `article` is the parsed article HTML (an empty document if there is none).
pub fn render_epub(item: &FeedItem, article: &Dom, images: &[SourceImage], version: &str, now: Micros) -> Vec<u8> {
    let imgs = epub_images(images);
    let mut by_source: HashMap<&str, &EpubImage> = HashMap::new();
    for im in &imgs {
        for s in &im.sources {
            by_source.entry(s).or_insert(im);
        }
    }

    let uid = format!("urn:uuid:{}", uuid5_url(&format!("karakeep:bookmark:{}", item.id)));
    let title = xml_text(&item.title);
    let author = if item.author.is_empty() { "Karakeep" } else { &item.author };

    let mut opf = String::with_capacity(2048);
    opf.push_str("<?xml version='1.0' encoding='utf-8'?>\n");
    opf.push_str("<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"id\" version=\"3.0\" prefix=\"rendition: http://www.idpf.org/vocab/rendition/#\">\n");
    opf.push_str(
        "  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n",
    );
    opf.push_str(&format!("    <meta property=\"dcterms:modified\">{}</meta>\n", iso_seconds(now)));
    opf.push_str(&format!("    <meta name=\"generator\" content=\"karakeep-opds {}\"/>\n", xml_attr(version)));
    opf.push_str(&format!("    <dc:identifier id=\"id\">{uid}</dc:identifier>\n"));
    opf.push_str(&format!("    <dc:title>{title}</dc:title>\n"));
    opf.push_str("    <dc:language>en</dc:language>\n");
    opf.push_str(&format!("    <dc:creator id=\"creator\">{}</dc:creator>\n", xml_text(author)));
    opf.push_str("  </metadata>\n  <manifest>\n");
    for im in &imgs {
        opf.push_str(&format!("    <item href=\"{}\" id=\"{}\" media-type=\"{}\"/>\n", im.path, im.uid, im.media_type));
    }
    opf.push_str("    <item href=\"style/book.css\" id=\"style\" media-type=\"text/css\"/>\n");
    opf.push_str("    <item href=\"content.xhtml\" id=\"chapter_0\" media-type=\"application/xhtml+xml\"/>\n");
    opf.push_str("    <item href=\"toc.ncx\" id=\"ncx\" media-type=\"application/x-dtbncx+xml\"/>\n");
    opf.push_str("    <item href=\"nav.xhtml\" id=\"nav\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n");
    opf.push_str("  </manifest>\n  <spine toc=\"ncx\">\n    <itemref idref=\"nav\"/>\n    <itemref idref=\"chapter_0\"/>\n  </spine>\n</package>\n");

    let chapter = format!(
        "<?xml version='1.0' encoding='utf-8'?>\n<!DOCTYPE html>
<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" epub:prefix=\"z3998: http://www.daisy.org/z3998/2012/vocab/structure/#\" lang=\"en\" xml:lang=\"en\">
  <head>\n    <title>{title}</title>\n    <link href=\"style/book.css\" rel=\"stylesheet\" type=\"text/css\"/>\n  </head>
  <body>{}</body>\n</html>\n",
        chapter_body(item, article, &imgs, &by_source)
    );

    let ncx = format!(
        "<?xml version='1.0' encoding='utf-8'?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">
  <head>\n    <meta content=\"{uid}\" name=\"dtb:uid\"/>\n    <meta content=\"0\" name=\"dtb:depth\"/>
    <meta content=\"0\" name=\"dtb:totalPageCount\"/>\n    <meta content=\"0\" name=\"dtb:maxPageNumber\"/>
  </head>\n  <docTitle>\n    <text>{title}</text>\n  </docTitle>
  <navMap>\n    <navPoint id=\"content\">\n      <navLabel>\n        <text>{title}</text>\n      </navLabel>
      <content src=\"content.xhtml\"/>\n    </navPoint>\n  </navMap>\n</ncx>\n"
    );

    let nav = format!(
        "<?xml version='1.0' encoding='utf-8'?>\n<!DOCTYPE html>
<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"en\" xml:lang=\"en\">
  <head>\n    <title>{title}</title>\n  </head>\n  <body>
    <nav epub:type=\"toc\" id=\"id\" role=\"doc-toc\">\n      <h2>{title}</h2>\n      <ol>\n        <li>
          <a href=\"content.xhtml\">{title}</a>\n        </li>\n      </ol>\n    </nav>\n  </body>\n</html>\n"
    );

    // Text is compressed hard. The images are deflated too, at the default level: measured on
    // real bookmarks it still saves about 7 % (JPEG metadata) for about 17 ms per MB, and lower
    // levels save next to nothing.
    let mut zip = Epub::new(now);
    zip.add("mimetype", None, b"application/epub+zip");
    zip.add("META-INF/container.xml", Some(9), CONTAINER_XML.as_bytes());
    zip.add("EPUB/content.opf", Some(9), opf.as_bytes());
    for im in &imgs {
        zip.add(&format!("EPUB/{}", im.path), Some(6), im.data);
    }
    zip.add("EPUB/style/book.css", Some(9), BOOK_CSS.as_bytes());
    zip.add("EPUB/content.xhtml", Some(9), chapter.as_bytes());
    zip.add("EPUB/toc.ncx", Some(9), ncx.as_bytes());
    zip.add("EPUB/nav.xhtml", Some(9), nav.as_bytes());
    zip.finish()
}

/// The EPUB's ZIP container. Written to a seekable buffer, so the sizes go in the local headers
/// (no data descriptors), as the EPUB container format prefers. Writing to memory with unique
/// names can't fail.
struct Epub {
    zip: zip::ZipWriter<Cursor<Vec<u8>>>,
    modified: zip::DateTime,
}

impl Epub {
    /// All entries get the modification time `modified` (MS-DOS time, UTC, 1980–2107).
    fn new(modified: Micros) -> Epub {
        let c = civil(modified);
        let modified = if c.year < 1980 {
            zip::DateTime::default()
        } else {
            zip::DateTime::from_date_and_time(
                c.year.min(2107) as u16,
                c.month as u8,
                c.day as u8,
                c.hour as u8,
                c.minute as u8,
                c.second as u8,
            )
            .unwrap_or_default()
        };
        Epub { zip: zip::ZipWriter::new(Cursor::new(Vec::new())), modified }
    }

    /// Adds an entry, stored or deflated at the given level.
    fn add(&mut self, name: &str, deflate: Option<i64>, data: &[u8]) {
        let method = if deflate.is_some() { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .compression_level(deflate)
            .last_modified_time(self.modified);
        self.zip.start_file(name, options).expect("start ZIP entry");
        self.zip.write_all(data).expect("write ZIP entry");
    }

    fn finish(self) -> Vec<u8> {
        self.zip.finish().expect("finish ZIP").into_inner()
    }
}

/// `_chapter_body`: source link, cover image (unless the article already shows it) and the
/// article, or a fallback text.
fn chapter_body(item: &FeedItem, article: &Dom, imgs: &[EpubImage], by_source: &HashMap<&str, &EpubImage>) -> String {
    let paths: HashMap<&str, &str> = by_source.iter().map(|(s, im)| (*s, im.path.as_str())).collect();
    let (mut article, used) = sanitize_article(article, &paths, &item.title);
    if article.is_empty() {
        article = fallback_article(item);
    }
    let source = if item.url.is_empty() {
        String::new()
    } else {
        format!("<p><a href=\"{}\">Source link</a></p>", xhtml_attr(&item.url))
    };
    let hero = match imgs.first() {
        Some(im) if !used.contains(im.path.as_str()) => format!("<figure><img src=\"{}\" alt=\"\"/></figure>", im.path),
        _ => String::new(),
    };
    format!("{source}\n{hero}\n{article}")
}

/// `_fallback_article`. Text notes use the original text, so the paragraphs are kept (the
/// original collapsed everything into one paragraph).
fn fallback_article(item: &FeedItem) -> String {
    let mut text = item.content.as_str();
    if item.kind == "text" && !py_strip(&item.text).is_empty() {
        text = &item.text;
    }
    if text.is_empty() {
        text = &item.summary;
    }
    if same_text(text, &item.title) {
        return "<p>No extracted article text is available for this bookmark.</p>".into();
    }
    let parts: Vec<String> = text
        .split('\n')
        .filter(|line| !py_strip(line).is_empty())
        .map(|line| format!("<p>{}</p>", xml_text(&clean_text(line))))
        .collect();
    if parts.is_empty() {
        return "<p>No extracted text is available for this bookmark.</p>".into();
    }
    parts.join("\n")
}

/// Reads back an EPUB: (name, stored, data) per entry, in order. The CRCs are checked. For tests.
#[cfg(test)]
pub fn unzip(epub: &[u8]) -> Vec<(String, bool, Vec<u8>)> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(Cursor::new(epub)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut f = archive.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            (f.name().unwrap().into_owned(), f.compression() == zip::CompressionMethod::Stored, data)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mimetype entry comes first and is stored, with no extra field, so the file starts with
    /// "mimetypeapplication/epub+zip" at byte 30. No entry has a data descriptor or extra fields.
    #[test]
    fn zip_container() {
        let item = FeedItem { id: "bm".into(), kind: "text".into(), title: "Åsa".into(), ..Default::default() };
        let images = [SourceImage { data: b"\x89PNG".to_vec(), media_type: "image/png".into(), source: String::new() }];
        // 2026-12-15 12:34:57 UTC.
        let book = render_epub(&item, &Dom::parse(""), &images, "test", 1_797_338_097 * crate::time::SECOND);
        assert_eq!(&book[..4], b"PK\x03\x04");
        assert_eq!(&book[30..58], b"mimetypeapplication/epub+zip");

        let le16 = |i: usize| u16::from_le_bytes([book[i], book[i + 1]]);
        let mut archive = zip::ZipArchive::new(Cursor::new(&book[..])).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            let f = archive.by_index_raw(i).unwrap();
            let h = f.header_start() as usize;
            assert_eq!(&book[h..h + 4], b"PK\x03\x04");
            assert_eq!(le16(h + 6) & 0x08, 0, "data descriptor flag");
            assert_eq!(le16(h + 28), 0, "extra field length");
            assert_eq!(f.extra_data_fields().count(), 0);
            let m = f.last_modified().unwrap();
            assert_eq!((m.year(), m.month(), m.day(), m.hour(), m.minute(), m.second()), (2026, 12, 15, 12, 34, 56));
            names.push((f.name().unwrap().into_owned(), f.compression()));
        }
        assert_eq!(names[0], ("mimetype".into(), zip::CompressionMethod::Stored));
        assert!(names[1..].iter().all(|(_, m)| *m == zip::CompressionMethod::Deflated));
    }

    #[test]
    fn images_dedupe() {
        let png = b"\x89PNG-same".to_vec();
        let im = |data: &[u8], mt: &str, src: &str| SourceImage {
            data: data.to_vec(),
            media_type: mt.into(),
            source: src.into(),
        };
        let input = [
            im(&png, "image/png", "https://a/1.png"),
            im(b"webp", "image/webp", "https://a/2.webp"),
            im(&png, "image/png", "https://a/copy.png"),
            im(b"jpeg", "image/jpeg", ""),
        ];
        let imgs = epub_images(&input);
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].path, "images/image-1.png");
        assert_eq!(imgs[1].path, "images/image-2.jpg");
        assert_eq!(imgs[0].sources, ["https://a/1.png", "https://a/copy.png"]);
    }

    #[test]
    fn uuid5() {
        // The value comes from the Python original (golden epub-link-full).
        assert_eq!(uuid5_url("karakeep:bookmark:bm_link_full"), "461a3daa-1cda-50ff-884f-5fc47ac29982");
    }
}
