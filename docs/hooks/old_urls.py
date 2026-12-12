"""MkDocs hook: keep the URLs of the old Jekyll site working.

The site used to be built with Jekyll, which served each page as `<page>.html`
(`cli.html`, `mcp.html`, ...). MkDocs serves it as `<page>/`. For every page,
this writes a `<page>.html` that redirects to `<page>/`, keeping the `#anchor`,
so links to the old URLs still land on the page. No plugin is needed.
"""

import html
import os

STUB = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Redirecting…</title>
<link rel="canonical" href="{url}">
<meta name="robots" content="noindex">
<script>location.replace("{target}" + location.hash)</script>
<meta http-equiv="refresh" content="0; url={target}">
</head>
<body><a href="{target}">This page has moved.</a></body>
</html>
"""


def on_post_build(config, **kwargs):
    site_dir = config["site_dir"]
    site_url = config.get("site_url") or ""
    for name in sorted(os.listdir(site_dir)):
        page = os.path.join(site_dir, name, "index.html")
        stub = os.path.join(site_dir, f"{name}.html")
        if not os.path.isfile(page) or os.path.exists(stub):
            continue
        target = html.escape(f"{name}/", quote=True)
        url = html.escape(f"{site_url}{name}/", quote=True)
        with open(stub, "w", encoding="utf-8") as out:
            out.write(STUB.format(target=target, url=url))
