#!/usr/bin/env python3
"""Regenerates the sample PDFs. Needs: reportlab, pypdf, Pillow, qpdf, DejaVu fonts.
The generated files are committed, so running the tests does not need Python."""
import io, os, subprocess, zlib
from PIL import Image, ImageDraw, ImageFont
from reportlab.lib.pagesizes import letter
from reportlab.lib.utils import ImageReader
from reportlab.pdfgen import canvas
from pypdf import PdfReader, PdfWriter
from pypdf.annotations import Text
from pypdf.generic import (ArrayObject, DictionaryObject, NameObject, NumberObject,
                           TextStringObject, StreamObject)

OUT = os.path.dirname(os.path.abspath(__file__))
W, H = letter
path = lambda n: os.path.join(OUT, n)
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"

def new(name):
    return canvas.Canvas(path(name), pagesize=letter, invariant=1)

def multicolumn():
    c = new("multicolumn.pdf")
    c.setTitle("Two Column Report"); c.setAuthor("Fixture Author")
    c.setFont("Helvetica-Bold", 18)
    c.bookmarkPage("p1"); c.addOutlineEntry("Introduction", "p1", 0)
    c.drawString(72, H - 72, "A Full Width Title Spanning Both Columns Of This Page")
    c.setFont("Helvetica", 10)
    # Deliberately drawn row by row so that stream order is wrong for reading.
    y = H - 110
    for i in range(1, 21):
        c.drawString(72, y, f"Alpha{i:02d} left column sentence goes here")
        c.drawString(330, y, f"Omega{i:02d} right column sentence goes here")
        y -= 14 if i != 10 else 30
    c.drawString(72, 120, "Visit the example website")
    c.linkURL("https://example.com/report", (72, 116, 220, 132))
    c.drawString(72, 100, "Go to the second page")
    c.linkAbsolute("second", "p2", (72, 96, 200, 112))
    c.showPage()
    c.bookmarkPage("p2"); c.addOutlineEntry("Details", "p2", 0)
    c.setFont("Helvetica", 12)
    c.drawString(72, H - 72, "Second page mentions the quetzal bird.")
    c.showPage(); c.save()
    w = PdfWriter(clone_from=path("multicolumn.pdf"))
    a = Text(rect=(300, 100, 320, 120), text="Please double-check this figure")
    a[NameObject("/T")] = TextStringObject("Reviewer")
    w.add_annotation(page_number=0, annotation=a)
    w.write(path("multicolumn.pdf"))

def text_image(lines, size=(2550, 3300)):
    img = Image.new("L", size, 255)
    d = ImageDraw.Draw(img); f = ImageFont.truetype(FONT, 70)
    for i, line in enumerate(lines):
        d.text((250, 300 + i * 130), line, font=f, fill=0)
    return img

def scanned():
    c = new("scanned.pdf")
    img = text_image(["The quick brown fox jumps over the lazy dog.",
                      "Invoice number 48213 was paid in March.",
                      "Scanned pages need optical recognition."])
    c.drawImage(ImageReader(img), 0, 0, W, H)
    c.showPage(); c.save()

def tables():
    c = new("tables.pdf")
    c.setFont("Helvetica", 11)
    c.drawString(72, H - 60, "Ruled table")
    rows = [["Item", "Quantity", "Price"], ["Widget, large", "4", "9.50"],
            ["Gadget", "12", "1.25"], ["=SUM(A1)", "-3", "0.00"]]
    xs = [72, 220, 320, 420]; top = H - 80
    for i in range(len(rows) + 1):
        c.line(xs[0], top - i * 22, xs[-1], top - i * 22)
    for x in xs:
        c.line(x, top, x, top - len(rows) * 22)
    for r, row in enumerate(rows):
        for k, cell in enumerate(row):
            c.drawString(xs[k] + 6, top - r * 22 - 15, cell)
    c.drawString(72, H - 240, "Borderless table")
    for r, row in enumerate([["City", "Country", "Code"], ["Lima", "Peru", "PE"],
                             ["Oslo", "Norway", "NO"], ["Cairo", "Egypt", "EG"]]):
        for k, cell in enumerate(row):
            c.drawString(72 + k * 130, H - 265 - r * 18, cell)
    # A vector bar chart for region export.
    c.setFillColorRGB(1, 0, 0)
    for k, h in enumerate([60, 100, 40]):
        c.rect(100 + k * 60, 150, 40, h, fill=1, stroke=0)
    c.showPage(); c.save()

def images():
    rgba = Image.new("RGBA", (200, 100), (0, 0, 0, 0))
    ImageDraw.Draw(rgba).rectangle((50, 25, 149, 74), fill=(0, 128, 255, 255))
    jpg = io.BytesIO(); Image.new("RGB", (640, 480), (200, 30, 30)).save(jpg, "JPEG", quality=90)
    open(path("source.jpg"), "wb").write(jpg.getvalue())
    c = new("images.pdf")
    c.drawImage(ImageReader(rgba), 72, 600, 200, 100, mask="auto")
    c.drawImage(path("source.jpg"), 72, 400, 160, 120)
    c.beginForm("stamp")
    c.drawImage(ImageReader(Image.new("L", (30, 30), 90)), 0, 0, 30, 30)
    c.endForm()
    c.saveState(); c.translate(400, 600); c.doForm("stamp"); c.restoreState()
    c.drawInlineImage(Image.new("RGB", (12, 12), (0, 255, 0)), 400, 500, 24, 24)
    # Same color layer, different transparency: these must stay two images.
    for k, alpha in enumerate((60, 200)):
        c.drawImage(ImageReader(Image.new("RGBA", (50, 50), (255, 0, 0, alpha))), 72 + k * 70, 300, 50, 50, mask="auto")
    c.showPage()
    c.drawImage(path("source.jpg"), 72, 400, 320, 240)
    c.showPage(); c.save()

def forms():
    c = new("forms.pdf")
    c.drawString(72, 740, "Application form")
    f = c.acroForm
    f.textfield(name="full_name", value="Ada Lovelace", x=72, y=690, width=220, height=20)
    f.checkbox(name="subscribe", checked=True, x=72, y=650)
    f.choice(name="colour", value="Green", options=["Red", "Green", "Blue"], x=72, y=600, width=120, height=22)
    c.showPage(); c.save()

def attachments():
    c = new("attachments.pdf")
    c.drawString(72, 740, "This file carries attachments and a signature field.")
    c.showPage(); c.save()
    w = PdfWriter(clone_from=path("attachments.pdf"))
    w.add_attachment("data.csv", b"a,b\n1,2\n")
    w.add_attachment("../../evil?name.sh", b"#!/bin/sh\necho never run\n")
    w.add_js("app.alert('never executed');")
    sig = w._add_object(DictionaryObject({
        NameObject("/Type"): NameObject("/Sig"), NameObject("/Filter"): NameObject("/Adobe.PPKLite"),
        NameObject("/SubFilter"): NameObject("/adbe.pkcs7.detached"),
        NameObject("/Name"): TextStringObject("Grace Hopper"), NameObject("/Reason"): TextStringObject("Approval"),
        NameObject("/M"): TextStringObject("D:20240305101500Z"),
        NameObject("/ByteRange"): ArrayObject([NumberObject(0), NumberObject(10), NumberObject(20), NumberObject(10)]),
        NameObject("/Contents"): TextStringObject("00")}))
    field = w._add_object(DictionaryObject({
        NameObject("/FT"): NameObject("/Sig"), NameObject("/T"): TextStringObject("approval"),
        NameObject("/V"): sig}))
    w._root_object[NameObject("/AcroForm")] = DictionaryObject({NameObject("/Fields"): ArrayObject([field])})
    w.write(path("attachments.pdf"))

def encrypted():
    base = path("multicolumn.pdf")
    run = lambda *a: subprocess.run(["qpdf", *a], check=True)
    run("--encrypt", "secret", "owner", "256", "--", base, path("encrypted.pdf"))
    run("--allow-weak-crypto", "--encrypt", "secret", "owner", "128", "--use-aes=y", "--", base, path("encrypted-aes128.pdf"))
    run("--encrypt", "", "owner", "256", "--extract=n", "--", base, path("restricted.pdf"))

def rotated():
    c = new("rotated.pdf")
    # A portrait page with /Rotate 90, drawn so that it reads upright when displayed.
    c.rotate(90)
    c.drawString(72, -100, "First line on a rotated page")
    c.drawString(72, -130, "Second line on a rotated page")
    c.setFillColorRGB(0, 0, 1); c.rect(72, -512, 100, 50, fill=1, stroke=0)
    c.showPage(); c.save()
    w = PdfWriter(clone_from=path("rotated.pdf"))
    w.pages[0][NameObject("/Rotate")] = NumberObject(90)
    w.write(path("rotated.pdf"))

def corrupted():
    good = open(path("multicolumn.pdf"), "rb").read()
    cut = good.rfind(b"xref")
    open(path("truncated.pdf"), "wb").write(good[:cut])
    open(path("garbage.pdf"), "wb").write(b"%PDF-1.7\n" + bytes(range(256)) * 20)
    c = new("broken-page.pdf")
    for i in range(1, 4):
        c.setFont("Helvetica", 12); c.drawString(72, 700, f"Healthy text on page {i}")
        if i == 2:
            c.drawImage(ImageReader(Image.new("RGB", (40, 40), (1, 2, 3))), 72, 500, 40, 40)
        c.showPage()
    c.save()
    w = PdfWriter(clone_from=path("broken-page.pdf"))
    page = w.pages[1]
    bad = StreamObject(); bad._data = b"this is not zlib data"
    bad[NameObject("/Filter")] = NameObject("/FlateDecode")
    page[NameObject("/Contents")] = ArrayObject([page.raw_get("/Contents"), w._add_object(bad)])
    for ref in page["/Resources"]["/XObject"].values():
        image = ref.get_object()
        image._data = b"broken image bytes"
        image[NameObject("/Filter")] = NameObject("/FlateDecode")
    w.write(path("broken-page.pdf"))

def large():
    c = canvas.Canvas(path("large.pdf"), pagesize=letter, invariant=1, pageCompression=1)
    for i in range(1, 1201):
        c.drawString(72, 700, f"Page number {i} of the large document")
        c.showPage()
    c.save()

def watermarked():
    """A made-up transcript under a diagonal watermark, as text and as a scan."""
    rows = [("Course", "Title", "Credits", "Grade"), ("BIO 101", "General Biology", "4", "A"),
            ("MATH 151", "Calculus One", "5", "A-"), ("ENGL 102", "College Writing", "3", "B"),
            ("HIST 201", "World History", "3", "A")]
    c = new("watermark.pdf")
    c.setFont("Helvetica-Bold", 16); c.drawString(72, H - 72, "Sample State University")
    c.setFont("Helvetica", 11); c.drawString(72, H - 92, "Student: Test Person   Term: Fall 2026")
    for i, row in enumerate(rows):
        for x, text in zip((78, 178, 378, 458), row):
            c.drawString(x, H - 144 - 22 * i, text)
    for k in range(len(rows) + 1):
        c.line(72, H - 130 - 22 * k, 520, H - 130 - 22 * k)
    for x in (72, 172, 372, 452, 520):
        c.line(x, H - 130, x, H - 130 - 22 * len(rows))
    c.translate(W / 2, H / 2); c.rotate(52)
    c.setFillColorRGB(.5, .5, .5); c.setFillAlpha(.3); c.setFont("Helvetica-Bold", 52)
    c.drawCentredString(0, 0, "UNOFFICIAL TRANSCRIPT")
    c.save()
    subprocess.run(["pdftoppm", "-r", "200", "-png", "-singlefile", path("watermark.pdf"), path("wm-tmp")], check=True)
    c = canvas.Canvas(path("watermark-scan.pdf"), pagesize=letter, invariant=1)
    c.drawImage(ImageReader(path("wm-tmp.png")), 0, 0, W, H)
    c.save()
    os.remove(path("wm-tmp.png"))

for make in (watermarked, multicolumn, scanned, tables, images, forms, attachments, encrypted, rotated, corrupted, large):
    make()
print("fixtures written to", OUT)
