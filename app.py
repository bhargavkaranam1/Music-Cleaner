"""The Music Cleaner window: scan a folder, review the songs against their spectrum, convert or bin the fakes."""
import ctypes
import queue
import shutil
import sys
import tempfile
import threading
import tkinter as tk
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from tkinter import filedialog, messagebox, ttk
from types import SimpleNamespace

import music_cleaner as mc  # first: it limits numpy's threads before numpy loads
import numpy as np
from mutagen.flac import FLAC

import drawing

PAGE, PANEL, RAISED, HOVER = "#141415", "#19191b", "#232325", "#2c2c2f"
LINE, TEXT, SECOND, MUTED = "#2f2f32", "#ededed", "#a1a1a6", "#85858b"
ACCENT, RED, GREEN, INK = "#e0a43a", "#ec6a6e", "#4cc38a", "#171717"
MAC = sys.platform == "darwin"
SANS, MONO = ("Helvetica Neue", "Menlo") if MAC else ("Segoe UI", "Consolas")
BIN = "Trash" if MAC else "Recycle Bin"

CONVERTED, KEPT, DELETED = "Converted", "Kept", "Deleted"
DOTS = {mc.FAKE: (RED, None), mc.CHECK: (None, ACCENT), mc.ERROR: (None, RED), mc.ORIGINAL: ("#55555a", None),
        CONVERTED: (GREEN, None), KEPT: (GREEN, None), DELETED: (None, MUTED)}
TABS = (("All", tuple(DOTS)), ("Likely fake", (mc.FAKE,)), ("Check", (mc.CHECK,)),
        ("Looks original", (mc.ORIGINAL,)), ("Errors", (mc.ERROR,)), ("Done", (CONVERTED, KEPT, DELETED)))
REPLACEABLE = (mc.FAKE, mc.CHECK)  # "Convert" bins the FLAC, so it never touches a ticked original
TICKABLE = (*REPLACEABLE, mc.ORIGINAL, KEPT, CONVERTED)  # all of these can go to the MP3 library


def files(count):
    return f"{count} file" if count == 1 else f"{count} files"


class App:
    def __init__(self, window):
        self.window, self.root, self.events, self.stop = window, None, queue.Queue(), threading.Event()
        self.songs, self.busy, self.shown, self.redraw, self.load = {}, False, None, None, None
        self.scale = 1 if MAC else window.winfo_fpixels("1i") / 96
        px = self.px
        window.title("Music Cleaner")
        window.configure(background=PAGE)
        width = min(px(1320), window.winfo_screenwidth() - px(40))
        height = min(px(800), window.winfo_screenheight() - px(100))
        window.geometry(f"{width}x{height}")
        window.minsize(min(px(1100), width), min(px(620), height))
        window.protocol("WM_DELETE_WINDOW", self.close)
        self.icon = tk.PhotoImage(file=Path(__file__).with_name("icon.png"))
        window.iconphoto(True, self.icon)
        self.style()

        header = ttk.Frame(window, padding=(px(24), px(16)))
        header.pack(fill="x")
        ttk.Label(header, text="Music Cleaner", style="Title.TLabel").pack(side="left")
        self.scan_button = ttk.Button(header, text="Scan folder", command=self.choose)
        self.scan_button.pack(side="right")
        self.folder = ttk.Label(header, style="Muted.TLabel")
        self.folder.pack(side="right", padx=px(16))

        bar = ttk.Frame(window, padding=(px(24), 0, px(24), px(12)))
        bar.pack(fill="x")
        self.tab, self.tabs = tk.StringVar(value="All"), {}
        for name, _ in TABS:
            self.tabs[name] = ttk.Radiobutton(bar, text=name, value=name, variable=self.tab, style="Tab.TRadiobutton",
                                              command=self.filter)
            self.tabs[name].pack(side="left", padx=(0, px(4)))
        self.tick_buttons = []
        for text, verdicts, on in (("Untick all", TICKABLE, False), ("Tick all check", (mc.CHECK,), True),
                                   ("Tick all fakes", (mc.FAKE,), True), ("Tick all", TICKABLE, True)):
            button = ttk.Button(bar, text=text, command=lambda v=verdicts, on=on: self.tick(v, on))
            button.pack(side="right", padx=(px(8), 0))
            self.tick_buttons.append((button, verdicts))
        self.tick_all_button = button  # shown under the All filter
        self.keep_all_button = ttk.Button(bar, text="Keep all", command=self.keep_all)  # shown under the Check filter

        footer = ttk.Frame(window, padding=(px(24), px(16)))
        footer.pack(side="bottom", fill="x")
        self.clean_button = ttk.Button(footer, style="Primary.TButton", command=self.convert_ticked)
        self.clean_button.pack(side="right")
        self.library_button = ttk.Button(footer, command=self.library_ticked)
        self.library_button.pack(side="right", padx=px(8))
        self.status = ttk.Label(footer, style="Second.TLabel", text="Scanning only reads your files")
        self.status.pack(side="left")
        self.progress = ttk.Progressbar(footer, style="Thin.Horizontal.TProgressbar", length=px(240))

        body = ttk.Frame(window, padding=(px(24), 0))
        body.pack(fill="both", expand=True)
        body.columnconfigure(0, weight=5, uniform="body")
        body.columnconfigure(1, weight=6, uniform="body")
        body.rowconfigure(0, weight=1)
        self.build_list(body)
        self.build_review(body)
        self.show()
        self.poll()

    def px(self, size):
        return round(size * self.scale)

    # Look

    def style(self):
        px, style = self.px, ttk.Style()
        style.theme_use("clam")
        style.configure(".", background=PAGE, foreground=TEXT, font=(SANS, -px(14)), borderwidth=0, focuscolor=ACCENT)
        for name, options in {
            "TLabel": {}, "Title.TLabel": {"font": (SANS, -px(18), "bold")},
            "Second.TLabel": {"foreground": SECOND}, "Muted.TLabel": {"foreground": MUTED, "font": (SANS, -px(13))},
            "Panel.TFrame": {"background": PANEL}, "Song.TLabel": {"background": PANEL, "font": (SANS, -px(20))},
            "Meta.TLabel": {"background": PANEL, "foreground": MUTED, "font": (MONO, -px(12))},
            "Reason.TLabel": {"background": PANEL, "foreground": SECOND},
            "Hint.TLabel": {"background": PANEL, "foreground": MUTED, "font": (SANS, -px(13))},
        }.items():
            style.configure(name, **options)

        radius, size = px(8), px(24)
        self.images = []  # Tk shows nothing if Python drops its reference to an image

        def box(fill, border=None, line=1):
            shape = np.zeros((size, size, 4)) if not (fill or border) else drawing.rounded(size, size, radius, fill, border, line)
            self.images.append(tk.PhotoImage(data=drawing.png(shape)))
            return self.images[-1]

        def button(name, kind, normal, *states, surface=PAGE, color=TEXT, off=MUTED, pad=16):
            style.element_create(f"{name}.box", "image", normal, *states, border=radius, padding=0, sticky="nsew")
            style.layout(f"{name}.{kind}" if name != "Plain" else kind, [(f"{name}.box", {"sticky": "nsew", "children": [
                ("Button.padding", {"sticky": "nsew", "children": [("Button.label", {"sticky": "nsew"})]})]})])
            style.configure(f"{name}.{kind}" if name != "Plain" else kind, background=surface, foreground=color,
                            padding=(px(pad), px(8)), anchor="center")
            style.map(f"{name}.{kind}" if name != "Plain" else kind, foreground=[("disabled", off)],
                      background=[("", surface)])

        ring = px(2)
        plain = (box(RAISED, LINE), ("disabled", box(PAGE, LINE)), ("focus", box(RAISED, ACCENT, ring)),
                 ("pressed", box(RAISED, LINE)), ("active", box(HOVER, LINE)))
        button("Plain", "TButton", *plain)
        button("Panel", "TButton", *plain, surface=PANEL)
        button("Delete", "TButton", *plain, surface=PANEL, color=RED)
        button("Primary", "TButton", box(TEXT), ("disabled", box(RAISED)), ("focus", box(TEXT, ACCENT, ring)),
               ("pressed", box("#d0d0d0")), ("active", box("#ffffff")), color=INK)
        button("Tab", "TRadiobutton", box(None), ("focus", "selected", box(RAISED, ACCENT, ring)),
               ("focus", box(None, ACCENT, ring)), ("selected", box(RAISED, LINE)), ("active", box(PANEL)),
               color=SECOND, pad=12)
        style.map("Tab.TRadiobutton", foreground=[("selected", TEXT), ("active", TEXT)])

        style.configure("Treeview", background=PANEL, fieldbackground=PANEL, foreground=TEXT, rowheight=px(36),
                        borderwidth=0)
        style.map("Treeview", background=[("selected", HOVER)], foreground=[("selected", TEXT)])
        style.configure("Treeview.Heading", background=PANEL, foreground=MUTED, font=(SANS, -px(12)), relief="flat",
                        padding=(px(4), px(12)))
        style.map("Treeview.Heading", background=[("", PANEL)])
        style.layout("Treeview", [("Treeview.treearea", {"sticky": "nsew"})])
        style.layout("Treeview.Item", [("Treeitem.padding", {"sticky": "nsew", "children": [
            ("Treeitem.image", {"side": "left"}), ("Treeitem.text", {"side": "left"})]})])
        style.configure("Treeview.Item", padding=(px(12), 0, 0, 0))
        style.layout("Vertical.TScrollbar", [("Vertical.Scrollbar.trough", {"sticky": "ns", "children": [
            ("Vertical.Scrollbar.thumb", {"expand": "1", "sticky": "nsew"})]})])
        style.configure("Vertical.TScrollbar", background="#3a3a3e", troughcolor=PANEL, bordercolor=PANEL,
                        lightcolor="#3a3a3e", darkcolor="#3a3a3e", width=px(10), gripcount=0)
        style.map("Vertical.TScrollbar", background=[("active", "#4a4a4f"), ("disabled", PANEL)],
                  lightcolor=[("disabled", PANEL)], darkcolor=[("disabled", PANEL)])
        style.configure("Thin.Horizontal.TProgressbar", background=TEXT, troughcolor=RAISED, bordercolor=RAISED,
                        lightcolor=TEXT, darkcolor=TEXT, thickness=px(4))

        # one picture per row state: the checkbox, then a dot for the verdict
        self.marks = {}
        for verdict, (fill, border) in DOTS.items():
            for ticked in (True, False):
                box_size, dot, mark = px(18), px(8), np.zeros((px(36), px(48), 4))
                if verdict in TICKABLE:
                    square = drawing.rounded(box_size, box_size, px(5), ACCENT if ticked else PANEL, None if ticked else MUTED)
                    if ticked:
                        drawing.check_mark(square, INK, 2 * self.scale)
                    top = (len(mark) - box_size) // 2
                    mark[top : top + box_size, :box_size] = square
                top = (len(mark) - dot) // 2
                mark[top : top + dot, px(28) : px(28) + dot] = drawing.rounded(dot, dot, dot / 2, fill, border, 1.5 * self.scale)
                self.marks[verdict, ticked] = tk.PhotoImage(data=drawing.png(mark))

    def build_list(self, body):
        px, frame = self.px, ttk.Frame(body, style="Panel.TFrame")
        frame.grid(row=0, column=0, sticky="nsew", padx=(0, px(16)))
        self.table = ttk.Treeview(frame, columns=("folder", "verdict"), selectmode="browse")
        for name, title, width in (("#0", "Song", 230), ("folder", "Folder", 110), ("verdict", "Verdict", 110)):
            self.table.heading(name, text=title, anchor="w")
            self.table.column(name, width=px(width), minwidth=px(80), stretch=name != "verdict")
        scroll = ttk.Scrollbar(frame, command=self.table.yview)
        self.table.configure(yscrollcommand=scroll.set)
        scroll.pack(side="right", fill="y")
        self.table.pack(fill="both", expand=True)
        self.table.bind("<ButtonRelease-1>", self.click)
        self.table.bind("<space>", lambda e: self.toggle(self.selected()))
        self.table.bind("<<TreeviewSelect>>", lambda e: self.show())
        self.empty = ttk.Frame(frame, style="Panel.TFrame")
        self.empty_text = ttk.Label(self.empty, style="Reason.TLabel", justify="center", anchor="center")
        self.empty_text.pack(pady=(0, px(16)))
        self.empty_button = ttk.Button(self.empty, text="Choose a music folder", style="Panel.TButton", command=self.choose)

    def build_review(self, body):
        px, panel = self.px, ttk.Frame(body, style="Panel.TFrame", padding=self.px(20))
        panel.grid(row=0, column=1, sticky="nsew")
        self.title = ttk.Label(panel, style="Song.TLabel")
        self.title.pack(fill="x")
        self.meta = ttk.Label(panel, style="Meta.TLabel")
        self.meta.pack(fill="x", pady=(px(4), px(12)))
        self.reason = ttk.Label(panel, style="Reason.TLabel")
        self.reason.pack(fill="x", pady=(0, px(12)))

        actions = ttk.Frame(panel, style="Panel.TFrame")
        actions.pack(side="bottom", fill="x")
        self.keep_button = ttk.Button(actions, text="Keep FLAC", style="Panel.TButton", command=self.keep)
        self.convert_button = ttk.Button(actions, text="Convert to MP3", style="Panel.TButton", command=self.convert_one)
        self.delete_button = ttk.Button(actions, text="Delete", style="Delete.TButton", command=self.delete)
        self.keep_button.pack(side="left")
        self.convert_button.pack(side="left", padx=px(8))
        self.delete_button.pack(side="right")
        hint = ttk.Label(panel, style="Hint.TLabel", text=(
            "An MP3 source ends in a flat, hard edge with black above it, near 16 kHz at 128 kbps, 19 kHz at 192 to 256 "
            "and 20 kHz at 320. A real recording fades out unevenly, or runs up to about 21 kHz."))
        hint.pack(side="bottom", fill="x", pady=px(16))
        self.canvas = tk.Canvas(panel, background=PANEL, highlightthickness=0, width=1, height=1)
        self.canvas.pack(fill="both", expand=True)

        def resized(event):
            for label in (hint, self.reason, self.title):
                label["wraplength"] = panel.winfo_width() - px(40)
            if self.redraw:
                self.window.after_cancel(self.redraw)
            self.redraw = self.window.after(80, self.draw)

        self.canvas.bind("<Configure>", resized)

    # List

    def refresh(self):
        """Bring every count and button in line with the songs."""
        verdicts = [song.verdict for song in self.songs.values()]
        for name, wanted in TABS:
            count = sum(v in wanted for v in verdicts)
            self.tabs[name]["text"] = f"{name}  {count}" if verdicts else name
        ticked = sum(song.ticked for song in self.songs.values())
        replace = sum(song.ticked and song.verdict in REPLACEABLE for song in self.songs.values())
        song = self.songs.get(self.shown)
        reviewable = song and not self.busy and song.verdict not in (CONVERTED, DELETED)
        self.clean_button["text"] = f"Convert {files(replace)}" if replace else "Convert ticked files"
        self.library_button["text"] = f"Add {files(ticked)} to MP3 library" if ticked else "Add to MP3 library"

        def enable(button, on):
            button.state(["!disabled" if on else "disabled"])

        enable(self.scan_button, not self.busy)
        enable(self.clean_button, replace and not self.busy)
        enable(self.library_button, ticked and not self.busy)
        enable(self.keep_button, reviewable and song.verdict != KEPT)
        enable(self.convert_button, reviewable and song.verdict != mc.ERROR)
        enable(self.delete_button, reviewable)
        for button, wanted in self.tick_buttons:
            enable(button, not self.busy and any(v in wanted for v in verdicts))
        enable(self.keep_all_button, not self.busy and mc.CHECK in verdicts)
        for button, tab in ((self.keep_all_button, mc.CHECK), (self.tick_all_button, "All")):
            if self.tab.get() == tab:
                button.pack(side="right", padx=(self.px(8), 0))
            else:
                button.pack_forget()
        if self.table.get_children():
            self.empty.place_forget()
        else:
            self.empty_text["text"] = ("Looking for FLAC files" if self.busy else "Nothing here" if self.songs
                                       else "No FLAC files in this folder" if self.root
                                       else "Find the FLACs that were made from MP3s")
            if self.songs or self.busy:
                self.empty_button.pack_forget()
            else:
                self.empty_button.pack()
            self.empty.place(relx=0.5, rely=0.5, anchor="center")

    def paint(self, row):
        song = self.songs[row]
        self.table.item(row, image=self.marks[song.verdict, song.ticked])
        self.table.set(row, "verdict", song.verdict)

    def filter(self):
        wanted = dict(TABS)[self.tab.get()]
        self.table.detach(*self.songs)
        for row, song in self.songs.items():
            if song.verdict in wanted:
                self.table.move(row, "", "end")
        self.refresh()

    def selected(self):
        return [row for row in self.table.selection() if row in self.songs]

    def click(self, event):
        row = self.table.identify_row(event.y)
        if row and self.table.identify_column(event.x) == "#0" and event.x < self.px(36):
            self.toggle([row])

    def toggle(self, rows):
        for row in rows:
            song = self.songs[row]
            if song.verdict in TICKABLE and not self.busy:
                song.ticked = not song.ticked
                self.paint(row)
        self.refresh()

    def tick(self, verdicts, on):
        for row, song in self.songs.items():
            if song.verdict in verdicts:
                song.ticked = on
                self.paint(row)
        self.refresh()

    def settle(self, row, verdict, reason):
        song = self.songs[row]
        song.verdict, song.reason, song.ticked = verdict, reason, False
        self.paint(row)
        if row == self.shown:
            self.reason["text"] = reason

    # Scan

    def choose(self):
        if folder := filedialog.askdirectory(title="Choose your music folder"):
            self.scan(Path(folder))

    def scan(self, root):
        self.table.delete(*self.songs)
        self.root, self.songs, self.shown, self.load = root, {}, None, None
        self.tab.set("All")
        self.folder["text"] = str(root) if len(str(root)) < 72 else f"…{str(root)[-70:]}"
        self.show()
        self.start("Scanning", lambda: mc.find_flacs(root), mc.analyse, self.scanned, self.scan_done)

    def scanned(self, path, result, error):
        verdict, reason = (mc.ERROR, str(error).replace(repr(str(path)), "This")) if error else result
        folder = str(path.parent.relative_to(self.root))
        row = self.table.insert("", "end", text=f" {path.stem}", values=("" if folder == "." else folder, verdict))
        self.songs[row] = SimpleNamespace(path=path, verdict=verdict, reason=reason, ticked=verdict == mc.FAKE)
        self.paint(row)
        if verdict not in dict(TABS)[self.tab.get()]:
            self.table.detach(row)

    def scan_done(self):
        order = list(DOTS)
        self.songs = dict(sorted(self.songs.items(), key=lambda s: (order.index(s[1].verdict), str(s[1].path).lower())))
        self.filter()
        self.status["text"] = f"Scanned {files(len(self.songs))}, nothing has been changed"
        if self.table.get_children() and not self.selected():
            self.select(self.table.get_children()[0])

    # Review

    def select(self, row):
        self.table.selection_set(row)
        self.table.focus(row)
        self.table.see(row)

    def show(self):
        """Fill the review panel for the selected song and load its spectrum in the background."""
        row = next(iter(self.selected()), None)
        if row and row == self.shown:
            return
        self.shown, self.spectrum, song = row, None, self.songs.get(row)
        self.title["text"] = song.path.stem if song else "No song selected"
        self.reason["text"] = song.reason if song else "Select a song to see its spectrum"
        self.meta["text"] = ""
        if self.load:
            self.window.after_cancel(self.load)
            self.load = None
        if song:
            self.message = "Reading the song"
            self.load = self.window.after(150, lambda: self.read(row, song))  # skip songs passed over with the arrow keys
        else:
            self.message = ""
        self.draw()
        self.refresh()

    def read(self, row, song):
        self.load = None
        if song.verdict in (CONVERTED, DELETED):
            self.message = "The FLAC is no longer in this folder"
            self.draw()
            return

        def work():
            meta, spectrum, message = "", None, ""
            try:
                info = FLAC(song.path).info
                meta = (f"{info.sample_rate / 1000:g} kHz   {info.bits_per_sample}-bit   "
                        f"{int(info.length // 60)}:{int(info.length % 60):02}   {song.path.stat().st_size / 1e6:.1f} MB")
                db, rate = mc.read_slices(song.path)
                if len(db) < 2:
                    raise ValueError("Too short to draw")
                edge = mc.treble_edge(db, rate)
                spectrum = db, rate, info.length, edge and edge[0]
            except Exception as e:
                message = f"No spectrum: {str(e).replace(repr(str(song.path)), 'this')}"

            def done():
                if self.shown == row and self.songs.get(row) is song:
                    self.meta["text"], self.spectrum, self.message = meta, spectrum, message
                    self.draw()

            self.events.put(done)

        threading.Thread(target=work, daemon=True).start()

    def draw(self):
        self.redraw = None
        canvas, px = self.canvas, self.px
        canvas.delete("all")
        left, bottom = px(44), px(24)
        width, height = canvas.winfo_width() - left, canvas.winfo_height() - bottom - px(8)
        if width < px(80) or height < px(80):
            return
        if not self.spectrum:
            canvas.create_text(canvas.winfo_width() / 2, canvas.winfo_height() / 2, text=self.message, fill=MUTED,
                               font=(SANS, -px(14)), width=width)
            return
        db, rate, length, cutoff = self.spectrum
        top, font = min(rate / 2000, 24), (MONO, -px(12))
        self.picture = tk.PhotoImage(data=drawing.png(drawing.spectrogram(db, rate, top * 1000, width, height)))
        canvas.create_image(left, px(8), image=self.picture, anchor="nw")

        def y(khz):
            return px(8) + height * (1 - khz / top)

        for khz in (5, 10, 15, 20):
            canvas.create_line(left - px(4), y(khz), left, y(khz), fill=MUTED)
            canvas.create_text(left - px(8), y(khz), text=f"{khz}k", anchor="e", fill=MUTED, font=font)
        for part in range(5):
            seconds = int(length * part / 4)
            canvas.create_text(left + width * part / 4, px(8) + height + px(8), fill=MUTED, font=font,
                               text=f"{seconds // 60}:{seconds % 60:02}", anchor=("nw", "n", "n", "n", "ne")[part])
        if cutoff:
            for x in range(left, left + width, px(12)):  # Windows paints Tk's own dashes with white gaps
                canvas.create_line(x, y(cutoff), min(x + px(7), left + width), y(cutoff), fill=ACCENT, width=px(1))
            label = canvas.create_text(left + width - px(8), y(cutoff) - px(6), text=f"Treble stops at {cutoff:.1f} kHz",
                                       anchor="se", fill=ACCENT, font=font)
            x0, y0, x1, y1 = canvas.bbox(label)
            canvas.tag_lower(canvas.create_rectangle(x0 - px(4), y0 - px(2), x1 + px(4), y1 + px(2), fill=PAGE, outline=""), label)

    # Decide

    def next_after(self, row):
        """The song to look at once this one is dealt with."""
        return self.table.next(row) or self.table.prev(row)

    def leave(self, row, neighbour):
        """Refilter after a decision and move on to the next song in the list."""
        self.filter()
        if neighbour in self.table.get_children():
            self.select(neighbour)
        elif row not in self.table.get_children():
            self.table.selection_set()

    def keep(self):
        row = self.shown
        neighbour = self.next_after(row)
        self.settle(row, KEPT, "You chose to keep this FLAC")
        self.leave(row, neighbour)

    def keep_all(self):
        rows = [row for row, song in self.songs.items() if song.verdict == mc.CHECK]
        for row in rows:
            self.settle(row, KEPT, "You chose to keep this FLAC")
        self.leave(self.shown, None)
        self.status["text"] = f"Kept {files(len(rows))}, nothing has been changed"

    def convert_one(self):
        song = self.songs[self.shown]
        if song.verdict == mc.ORIGINAL and not messagebox.askokcancel("Convert to MP3", (
                f"{song.path.name} looks original.\n\nConvert it anyway? The FLAC goes to the {BIN}.")):
            return
        self.convert([self.shown])

    def convert_ticked(self):
        rows = [row for row, song in self.songs.items() if song.ticked and song.verdict in REPLACEABLE]
        unsure = sum(self.songs[row].verdict == mc.CHECK for row in rows)
        warning = f"{files(unsure)} marked Check could be genuine.\n\n" if unsure else ""
        if messagebox.askokcancel("Convert to MP3", (
                f"Convert {files(len(rows))} to 320 kbps MP3?\n\n{warning}Each FLAC goes to the {BIN}, or to a "
                f"'{mc.REMOVED}' folder if the drive has none, once its MP3 has been checked.")):
            self.convert(rows)

    def library_ticked(self):
        root, by_path = self.root, {song.path: row for row, song in self.songs.items() if song.ticked}
        folder = filedialog.askdirectory(title="Choose or create a folder for the MP3 library")
        if not folder:
            return
        library = Path(folder)
        if library.resolve() == root.resolve():
            messagebox.showinfo("MP3 library", "Choose a different folder from the one you scanned.")
            return
        added, failed = [], []

        def finished(path, new, error):
            row = by_path[path]
            if error:
                failed.append(row)
                self.songs[row].reason = f"Not added to the MP3 library: {error}"
                return
            if new:
                added.append(row)
            self.songs[row].ticked = False  # so a later "Convert" does not bin FLACs ticked only for the library
            self.paint(row)

        def done():
            there = len(by_path) - len(added) - len(failed)
            self.status["text"] = (f"Added {files(len(added))} to {library.name or library}" + (f", {there} already there" if there else "")
                                   + (f", {len(failed)} failed and still ticked" if failed else ""))
            if failed:
                self.tab.set("All")
                self.filter()
                self.shown = None  # its reason has changed
                self.table.selection_set()
                self.select(failed[0])

        self.start("Adding to MP3 library", lambda: by_path, lambda path: mc.add_to_library(path, root, library), finished, done)

    def convert(self, rows):
        root = self.root
        self.act("Converting", rows, lambda path: mc.clean(path, root), CONVERTED)

    def delete(self):
        song, root = self.songs[self.shown], self.root
        if messagebox.askokcancel("Delete FLAC", (
                f"Delete {song.path.name} without making an MP3?\n\nIt goes to the {BIN}, or to a '{mc.REMOVED}' "
                "folder if the drive has none.")):
            self.act("Deleting", [self.shown], lambda path: f"FLAC moved to {mc.remove(path, root)}, no MP3 made", DELETED)

    def act(self, doing, rows, job, verdict):
        by_path = {self.songs[row].path: row for row in rows}
        shown = self.shown
        neighbour = self.next_after(shown) if rows == [shown] else None
        failed = []

        def finished(path, result, error):
            if error:
                failed.append(path)
            self.settle(by_path[path], mc.ERROR if error else verdict, str(error) if error else result)

        def done():
            self.leave(shown, neighbour)
            good = files(len(rows) - len(failed))
            self.status["text"] = f"{verdict} {good}" + (f", {len(failed)} failed, see Errors" if failed else "")

        self.start(doing, lambda: by_path, job, finished, done)

    # Background work

    def start(self, doing, list_files, job, on_result, on_done):
        """Run job on every file in the background; results come back to the window through a queue."""
        self.busy = True
        self.status["text"] = doing
        self.refresh()

        def work():
            paths = list(list_files())

            def begin():
                self.progress.configure(maximum=max(1, len(paths)), value=0)
                self.progress.pack(side="left", padx=self.px(16))

            def step(count, *result):
                on_result(*result)
                self.progress["value"] = count
                self.status["text"] = f"{doing} {count} of {len(paths)}"
                self.refresh()

            def end():
                self.busy = False
                self.progress.pack_forget()
                on_done()
                self.refresh()

            self.events.put(begin)
            with ThreadPoolExecutor(mc.WORKERS) as pool:
                jobs = {pool.submit(lambda p=p: None if self.stop.is_set() else job(p)): p for p in paths}
                for count, done in enumerate(as_completed(jobs), 1):
                    error = done.exception()
                    self.events.put(lambda a=(count, jobs[done], None if error else done.result(), error): step(*a))
            self.events.put(end)

        self.worker = threading.Thread(target=work)
        self.worker.start()

    def poll(self):
        while not self.events.empty():
            self.events.get()()
        self.window.after(50, self.poll)

    def close(self):
        self.stop.set()  # files already being converted finish first; the rest are left alone
        self.window.destroy()


def self_test(song):
    """Prove that a packaged app can scan, convert and bin. Works on a copy and writes the outcome next to the song."""
    with tempfile.TemporaryDirectory() as folder:
        copy = Path(shutil.copy(song, Path(folder, "Music Cleaner self-test.flac")))
        try:
            outcome = f"ok: {mc.analyse(copy)[0]}; {mc.clean(copy, folder)}"
        except Exception as e:
            outcome = f"failed: {e!r}"
    song.with_suffix(".txt").write_text(outcome, encoding="utf8")
    return not outcome.startswith("ok")


def main():
    if sys.platform == "win32":
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
    window = tk.Tk()
    window.withdraw()
    App(window)
    if sys.platform == "win32":  # dark title bar
        window.update_idletasks()
        ctypes.windll.dwmapi.DwmSetWindowAttribute(int(window.wm_frame(), 16), 20, ctypes.byref(ctypes.c_int(1)), 4)
    window.deiconify()
    if sys.argv[1:2] == ["--self-test"]:
        window.update()
        sys.exit(self_test(Path(sys.argv[2])))
    window.mainloop()


if __name__ == "__main__":
    main()
