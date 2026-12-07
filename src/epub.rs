//! EPUB 3 with the same files and structure as the Python original (which used EbookLib):
//! mimetype, container.xml, content.opf, images, stylesheet, the chapter, toc.ncx and nav.xhtml.

use std::collections::HashMap;

use crate::karakeep::FeedItem;
use crate::sanitize::sanitize_article;
use crate::text::{clean_text, py_strip, same_text, xhtml_attr, xml_attr, xml_text};
use crate::time::{Micros, iso_seconds};
use crate::zip::{Method, Writer};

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

/// `render_epub`.
pub fn render_epub(item: &FeedItem, article_html: &str, images: &[SourceImage], version: &str, now: Micros) -> Vec<u8> {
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
        chapter_body(item, article_html, &imgs, &by_source)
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

    // Text is compressed hard; the images are JPEG/PNG/GIF already, so a lighter level is enough.
    let mut zip = Writer::new(now);
    zip.add("mimetype", Method::Store, b"application/epub+zip");
    zip.add("META-INF/container.xml", Method::Deflate(9), CONTAINER_XML.as_bytes());
    zip.add("EPUB/content.opf", Method::Deflate(9), opf.as_bytes());
    for im in &imgs {
        zip.add(&format!("EPUB/{}", im.path), Method::Deflate(6), im.data);
    }
    zip.add("EPUB/style/book.css", Method::Deflate(9), BOOK_CSS.as_bytes());
    zip.add("EPUB/content.xhtml", Method::Deflate(9), chapter.as_bytes());
    zip.add("EPUB/toc.ncx", Method::Deflate(9), ncx.as_bytes());
    zip.add("EPUB/nav.xhtml", Method::Deflate(9), nav.as_bytes());
    zip.finish()
}

/// `_chapter_body`: source link, cover image (unless the article already shows it) and the
/// article, or a fallback text.
fn chapter_body(
    item: &FeedItem,
    article_html: &str,
    imgs: &[EpubImage],
    by_source: &HashMap<&str, &EpubImage>,
) -> String {
    let paths: HashMap<&str, &str> = by_source.iter().map(|(s, im)| (*s, im.path.as_str())).collect();
    let (mut article, used) = sanitize_article(article_html, &paths, &item.title);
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

#[cfg(test)]
mod tests {
    use super::*;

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
