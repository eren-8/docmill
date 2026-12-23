"""Makes image-only copies of the PDFs of opendataloader-bench: clean ones, and ones tilted with noise.

Usage: python eval/make_scans.py <opendataloader-bench folder> <output folder> [--held-out]
Needs pymupdf, pillow and numpy. Score them with public_bench.py --scans <output folder>/scan/pdfs
"""
import io, pathlib, sys
import numpy as np, pymupdf
from PIL import Image,ImageFilter
from concurrent.futures import ProcessPoolExecutor
B,out=pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]); DEV={1,3,4,8,10,14,16,17,18,19}
def one(i):
    src=pymupdf.open(B/f"pdfs/01030000000{i:03}.pdf"); rng=np.random.default_rng(i)
    for kind in("clean","scan"):
        d=out/kind/"pdfs"; d.mkdir(parents=True,exist_ok=True); o=pymupdf.open()
        for p in src:
            x=p.get_pixmap(dpi=200,alpha=False); a=Image.frombytes("RGB",(x.width,x.height),x.samples)
            if kind=="scan":
                a=a.convert("L").rotate(rng.uniform(-1.3,1.3),fillcolor=255,resample=Image.BICUBIC).filter(ImageFilter.GaussianBlur(.7))
                a=np.asarray(a,float)*.85+25; a=Image.fromarray((a+rng.normal(0,7,a.shape)).clip(0,255).astype("uint8"))
            b=io.BytesIO(); a.save(b,"JPEG",quality=95 if kind=="clean" else 65)
            q=o.new_page(width=p.rect.width,height=p.rect.height); q.insert_image(q.rect,stream=b.getvalue())
        o.save(d/f"01030000000{i:03}.pdf")
if __name__=="__main__":
    with ProcessPoolExecutor(4) as ex: list(ex.map(one,[i for i in range(1,201) if ((i-1)//10 in DEV) != ('--held-out' in sys.argv)]))
