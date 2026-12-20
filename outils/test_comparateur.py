"""Vérifications hors ligne du comparateur REngine. Python 3.10+, Playwright et Chromium."""
from __future__ import annotations

import argparse
import json
import re
import shutil
import time
from pathlib import Path
from playwright.sync_api import sync_playwright


def oracle(left, right):
    """Recalculer indépendamment les ensembles de chemins et de contenus."""
    def table(snapshot):
        return {key: [snapshot['sources'][i] for i in ids] for key, *ids in snapshot['rows']}

    a, b = table(left), table(right)
    common = a.keys() & b.keys()
    added, removed = b.keys() - common, a.keys() - common
    replaced = {key for key in common if a[key][0] != b[key][0]}
    checked = 'sha256' in left and 'sha256' in right
    def digests(snapshot):
        return {r[0]: checks for r, checks in zip(snapshot['rows'], snapshot.get('sha256', ()))}
    fa, fb = digests(left), digests(right)
    changed = {key for key in common if fa[key][0] != fb[key][0]} if checked else set()
    hidden = {key for key in common - replaced - changed
              if a[key][1:] != b[key][1:] or (checked and fa[key][1:] != fb[key][1:])}
    categories = {'Ajout': added, 'Disparition': removed, 'Source modifiée': replaced,
                  'Versions masquées': hidden}
    if checked:
        categories['Contenu modifié'] = changed - replaced
    differences = {k: {'path': k, 'before': a.get(k, []), 'after': b.get(k, []), 'change': name}
                   for name, keys in categories.items() for k in keys}
    if 'sha256' in left or 'sha256' in right:
        for key, item in differences.items():
            item['content'] = ('unknown' if key not in common or not checked else
                               'different' if key in changed else 'equal')
            item['sha256'] = [fa.get(key), fb.get(key)]
    return (len(a.keys() | b.keys()), [len(differences), *map(len, categories.values())],
            [differences[path] for path in sorted(differences)])


def check(browser, args):
    failures, clipboard = [], []

    def page_for(path):
        p = browser.new_page(viewport={'width': 1440, 'height': 977}, locale='fr-FR',
                             offline=True, accept_downloads=True)
        p.set_default_timeout(15000)
        p.on('pageerror', lambda e: failures.append(str(e)))
        p.on('console', lambda c: failures.append(c.text) if c.type == 'error' else None)
        p.on('request', lambda r: failures.append(r.url) if r.url.startswith(('http:', 'https:')) else None)
        p.on('dialog', lambda d: (clipboard.append(d.default_value), d.dismiss()))
        p.set_content(path.read_text(encoding='utf-8'))
        return p

    def download(p):
        with p.expect_download() as info:
            p.click('#export')
        return json.loads(info.value.path().read_text(encoding='utf-8'))

    p = page_for(args.page)
    demo = json.loads(p.locator('#example').text_content())

    def counts():
        return [int(re.sub(r'\D', '', s)) if s != '—' else None
                for s in p.locator('#metrics button:visible strong').all_inner_texts()]

    def load(side, data, label='source.json'):
        body = data if isinstance(data, bytes) else json.dumps(data, ensure_ascii=False).encode()
        p.set_input_files('#pick-' + side, {'name': label, 'mimeType': 'application/json', 'buffer': body})
        p.wait_for_selector('#' + side + '[aria-busy]', state='detached')

    def metric(index):
        return p.locator('#metrics button').nth(index)

    def measure(mode):
        for w in (320, 360, 390, 410, 480, 640, 760, 761, 768, 900, 1024, 1280, 1440, 1920):
            p.set_viewport_size({'width': w, 'height': 977})
            p.evaluate('window.scrollTo(0,0)')
            assert p.evaluate('document.documentElement.scrollWidth <= innerWidth'), (mode, w)
            if args.images and w in (390, 1440):
                suffix = ('' if w == 1440 else '-mobile') + ('' if mode == 'bilan' else '-' + mode)
                p.screenshot(path=args.images / ('comparaison' + suffix + '.png'))
        p.set_viewport_size({'width': 1440, 'height': 977})

    assert p.locator('#report').is_hidden() and p.locator('#clear').is_disabled()
    measure('accueil')
    p.click('#demo')
    compared, totals, diffs = oracle(*demo)
    assert totals == [33, 4, 3, 21, 2, 3]
    assert counts() == totals and not p.is_visible('#partial')
    full = download(p)
    assert full == {'versionComparaison': 1, 'partial': False, 'simulation': False,
                    'content': {'checked': 136, 'changed': 23, 'unreadablePaths': 0},
                    'compared': compared, 'skipped': 0, 'filtered': False, 'differences': diffs}
    p.click('#copy')
    assert (clipboard and str(compared) in clipboard[-1]) or 'copié' in p.inner_text('#copy')
    for i, n in enumerate(totals):
        metric(i).click()
        assert p.locator('#changes summary').count() == min(n, 30)
    metric(5).click()
    p.locator('#changes summary').first.click()
    assert p.locator('#changes details[open] .stack ol').count() == 2
    measure('bilan')
    subset = download(p)
    assert subset['filtered'] and subset['differences'] == [d for d in diffs if d['change'] == 'Contenu modifié']
    assert p.locator('#changes details[open] code').count() == 4
    assert len(p.locator('#changes details[open] code').first.inner_text()) == 64
    assert sum(d["sha256"][0][0][0] == d["sha256"][1][0][0] for d in subset["differences"]) == 2
    p.click('#reset')
    for effect, n in [('different', 23), ('equal', 3), ('unknown', 7)]:
        p.select_option('#effect', effect)
        assert counts()[0] == n, (effect, counts(), n)
        assert download(p)['differences'] == [d for d in diffs if d['content'] == effect]
    p.select_option('#effect', 'broken')
    assert counts()[0] == 0 and p.is_disabled('#export')
    p.click('#reset')
    p.fill('#search', '/DATA/' + diffs[0]['path'].replace('\\', '/').upper())
    assert counts()[0] == 1
    p.fill('#search', 'Aucun_objet_avec_ce_nom')
    assert p.is_visible('#none') and p.is_disabled('#export')
    p.click('#reset')
    name = demo[0]['sources'][1]
    p.select_option('#origin', name)
    assert counts()[0] == sum(name in d['before'] + d['after'] for d in diffs)
    p.click('#swap')
    _, rev_totals, rev_diffs = oracle(*reversed(demo))
    assert counts() == rev_totals and download(p)['differences'] == rev_diffs
    load('left', demo[0], 'test-avant.json')
    assert p.is_hidden('#report') and 'Choisir' in p.inner_text('#right')
    load('right', demo[1], 'test-apres.json')
    assert counts() == totals
    print('Exemple vérifié par un calcul indépendant, export complet et filtré, 14 largeurs, 2 sens.', flush=True)

    # Compatibilité avec les inventaires qui ne contiennent que les priorités.
    quick = [{k: v for k, v in d.items() if k != 'sha256'} for d in demo]
    load('left', quick[0])
    assert counts() == [29, 4, 3, 21, 1] and p.is_hidden('#effect')
    assert download(p)['differences'] == oracle(quick[0], demo[1])[2]
    load('right', quick[1])
    assert counts() == [29, 4, 3, 21, 1]
    assert download(p)['differences'] == oracle(*quick)[2]
    # Identifiants déplacés après insertion d'une archive vide, aucun véritable changement.
    same = dict(quick[0], sources=['Vide.bsa'] + demo[0]['sources'],
                rows=[[k] + [i + 1 for i in ids] for k, *ids in demo[0]['rows']])
    load('right', same)
    assert counts() == [0] * 5 and p.is_visible('#none')
    filtered = dict(quick[1], filtered=True, rows=demo[1]['rows'][:25])
    load('right', filtered)
    subset = download(p)
    a = {row[0] for row in demo[0]['rows']}
    b = {row[0] for row in filtered['rows']}
    assert subset['partial'] and subset['compared'] == len(a & b) and subset['skipped'] == len(a ^ b)
    assert counts()[1:3] == [0, 0] and all(d['path'] in a & b for d in subset['differences'])
    load('right', dict(filtered, rows=[]))
    assert counts() == [0] * 5 and p.is_visible('#partial') and 'Aucun chemin' in p.inner_text('#none')

    special = '<img src=x onerror=alert(1)>'
    a = {'version': 1, 'filtered': False, 'sources': ['Libre', special, 'B.bsa'],
         'rows': [['un', 0, 1], ['deux', 0], ['trois', 2], ['quatre', 0], [special, 0]]}
    b = {'sources': a['sources'], 'active': [False, True, True],
         'rows': [{'path': 'un', 'original': 0, 'selected': 1}, {'path': 'deux', 'original': 0, 'selected': None},
                  {'path': 'trois', 'original': 2, 'selected': 2}, {'path': special, 'original': 0, 'selected': None}]}
    load('left', a)
    load('right', b)
    assert counts() == [3, 0, 2, 1, None] and metric(4).is_disabled()
    assert special in p.inner_text('#changes') and p.locator('img').count() == 0
    assert download(p)['skipped'] == 1
    p.click('#swap')
    assert counts() == [3, 2, 0, 1, None]
    p.click('#swap')
    metric(3).click()
    for bad in (b'{', b'<html>non reconnu</html>', None, [], {}, dict(a, version=2), dict(a, filtered=None),
                dict(a, rows=[['a', 0], ['a', 1]]), dict(a, rows=[['x', 2, 1]]),
                dict(a, rows=[['x', 3]]), dict(a, rows=[['y']]), dict(a, sources=[]),
                dict(b, active=[True]), dict(b, active=[False, False, True]), dict(b, active=[True]*3),
                dict(a, sha256=None), dict(a, sha256=[]), dict(a, scanErrors=-1), dict(a, unavailable=2),
                dict(a, rows=[['x', 1]], sha256=[[]]), dict(a, rows=[['x', 0]], sha256=[[[1, 'g'*64]]]),
                dict(a, rows=[['x', 1]], sha256=[[[-1, 'a'*64]]])):
        load('right', bad, 'invalide.json')
        assert p.is_visible('#error') and counts() == [3, 0, 2, 1, None]
        assert metric(3).get_attribute('aria-pressed') == 'true'
    p.click('#clear')
    assert p.is_hidden('#report') and p.is_hidden('#error')
    print('Renouvellement des indices, périmètres partiels, données invalides, texte littéral et remise à zéro validés.', flush=True)

    # Ne pas confondre une archive rejetée et un vrai retrait.
    tiny = dict(version=1, filtered=False, sources=['Fichiers libres', 'A.bsa'],
                rows=[['seul', 1], ['commun', 0]], sha256=[[[1, 'a'*64]], [[3, 'b'*64]]])
    incomplete = dict(tiny, rows=[['commun', 0]], sha256=[[None]],
                      unavailable=['A.bsa', special], scanErrors=1)
    load('left', tiny)
    load('right', incomplete)
    assert counts() == [1, 0, 0, 0, 0, 0, 1]
    result = download(p)
    assert result['partial'] and result['skipped'] == 1 and result['compared'] == 1
    assert result['mountIssues'][1] == {'unavailable': ['A.bsa', special], 'scanErrors': 1}
    assert result['differences'][0]['content'] == 'broken'
    assert special in p.inner_text('#partial') and p.locator('img').count() == 0
    p.select_option('#effect', 'broken')
    assert counts()[0] == 1
    load('left', incomplete)
    assert counts() == [1, 0, 0, 0, 0, 0, 1] and download(p)['content']['checked'] == 0
    print("Une version illisible n'est pas une égalité, une archive rejetée n'est pas un retrait.", flush=True)

    if args.inspecteur:
        report = page_for(args.inspecteur)
        original = args.inspecteur.read_bytes()
        load('left', original, 'rapport.html')
        load('right', original + b'<script>alert("lecture")</script><img src="https://example.invalid/">',
             'second.html')
        assert counts() == [0]*6 and len(clipboard) <= 1
        load('right', demo[1])
        assert download(p)['differences'] == diffs
        print('Comparaison des inventaires HTML et JSON sans exécuter le contenu importé.', flush=True)
        for i in range(len(demo[0]['sources'])):
            report.locator('#switches input').nth(i).click()
            sim = download(report)
            load('right', sim)
            assert p.is_hidden('#error'), p.inner_text('#error')
            current = {x[0]: demo[0]['sources'][x[1]] for x in demo[0]['rows']}
            expected = {r['path']: sim['sources'][r['selected']] if r['selected'] is not None else None
                        for r in sim['rows']}
            assert expected.keys() == current.keys()
            diff = {k for k, value in current.items() if value != expected[k]}
            missing = list(expected.values()).count(None)
            assert counts() == [len(diff), 0, missing, len(diff)-missing, None, 0]
            for (path, *indices), sums, active in zip(demo[0]['rows'], demo[0]['sha256'], sim['sha256']):
                rank = next((j for j, k in enumerate(indices) if sim['active'][k]), None)
                assert active == ([] if rank is None else [sums[rank]]), path
            if diff:
                result = download(p)
                assert {d['path'] for d in result['differences']} == diff
        report.close()
        print('Sept exports authentiques du rapport HTML lus et vérifiés.', flush=True)

    # Les contrôles de transferts portent sur des fichiers physiques et
    # ne peuvent pas être mélangés à une simulation des priorités du VFS.
    p.click('#clear')
    raw = dict(scope='files', version=1, files=[
        ['copie.bsa', 2**32+17, 'a'*64], ['avant.esm', 13, 'c'*64],
        ['même taille.esp', 4, 'd'*64], ['stable.nam', 0, 'e'*64]])
    other = dict(raw, files=[
        ['copie.bsa', 2**32, 'b'*64], ['apres.esm', 11, 'a'*64],
        ['même taille.esp', 4, 'f'*64], ['stable.nam', 0, 'e'*64]])
    load('left', raw)
    load('right', demo[1])
    assert p.is_visible('#error') and p.is_hidden('#report')
    load('right', other)
    assert counts() == [4, 1, 1, 2] and '1 fichier identique' in p.inner_text('#coverage')
    assert '17 octets' in p.inner_text('#changes') and 'Même taille' in p.inner_text('#changes')
    p.locator('#changes summary').nth(2).click()
    assert p.locator('#changes details[open] .stack code').count() == 2
    measure('transfert')
    data = download(p)
    assert data['scope'] == 'files' and data['content']['checked'] == 3
    assert data['content']['changed'] == 2 and len(data['differences']) == 4
    p.click('#swap')
    assert '+ 17 octets' in p.inner_text('#changes') and counts() == [4, 1, 1, 2]
    for bad in [dict(raw, files=[]), dict(raw, files=raw['files']*2), dict(raw, files=[['p', 1, '-']]),
                dict(raw, version=2), dict(raw, scope='bad'), demo[0]]:
        load('right', bad)
        assert p.is_visible('#error') and counts() == [4, 1, 1, 2]
    load('right', other)
    assert counts() == [0, 0, 0, 0] and 'même empreinte' in p.inner_text('#none')
    if args.transfert:
        load('left', (args.transfert / 'depart.json').read_bytes())
        load('right', (args.transfert / 'arrivee.json').read_bytes())
        assert counts() == [4, 1, 1, 2]
        assert '3 fichiers identiques' in p.inner_text('#coverage')
        if (args.transfert / 'arbre-avant.json').is_file():
            p.click('#clear')
            load('left', (args.transfert / 'arbre-avant.json').read_bytes())
            load('right', (args.transfert / 'arrivee.json').read_bytes())
            assert p.is_visible('#error') and '--complet' in p.inner_text('#error')
            assert p.is_hidden('#report')
            load('right', (args.transfert / 'arbre-apres.json').read_bytes())
            assert counts() == [1, 0, 0, 1] and '11 fichiers identiques' in p.inner_text('#coverage')
            assert 'Sous-dossiers inclus' in p.inner_text('#coverage')
            assert 'Musique/Forêt/' in p.inner_text('#changes') and 'Même taille' in p.inner_text('#changes')
            for query in [r'Data\Musique\Forêt', 'musique/forêt/vent.mp3']:
                p.fill('#search', query)
                assert counts()[0] == 1
            data = download(p)
            assert data['scope'] == 'tree'
            assert data['differences'][0]['path'] == 'Musique/Forêt/vent.mp3'
            p.fill('#search', 'Musique/Aube')
            assert p.is_disabled('#export')
            p.click('#reset')
            measure('complet')
            print('Contrôle complet et recherche par dossier, sans mélange des périmètres.', flush=True)
    p.click('#clear')
    tree = dict(raw, scope='tree')
    load('left', tree)
    load('right', other)
    assert p.is_visible('#error') and p.is_hidden('#report')
    load('right', dict(other, scope='tree'))
    assert p.is_hidden('#error') and counts() == [4, 1, 1, 2]
    assert download(p)['scope'] == 'tree'
    p.click('#clear')
    print('Tailles 64 bits, écarts à taille égale, inversion et séparation des deux formats validés.', flush=True)

    if args.grand:
        large = json.loads(args.grand.read_text(encoding='utf-8'))
        updated = dict(large, sources=[s+'.remplacement' for s in large['sources']])
        start = time.perf_counter()
        load('left', large)
        load('right', updated)
        elapsed = time.perf_counter() - start
        n = len(large['rows'])
        expected = [n, 0, 0, n, 0] + ([0] if 'sha256' in large else [])
        assert counts() == expected and p.locator('#changes summary').count() == 30
        p.click('#next')
        assert p.inner_text('#slice').startswith('31–60')
        p.click('#prev')
        assert p.is_disabled('#prev')
        p.fill('#search', large['rows'][-1][0])
        assert counts()[0] == 1
        print(n, 'changements, deux imports et calcul en', round(elapsed, 3), 's, pagination et filtre vérifiés.', flush=True)
    assert not failures, failures
    print('Succès. Aucune erreur de script, aucune requête réseau.', flush=True)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('page', nargs='?', type=Path, default=Path(__file__).with_name('comparer.html'))
    cli.add_argument('--images', type=Path, help='Dossier de sortie des captures')
    cli.add_argument('--grand', type=Path, help='Inventaire intégral avec plus de 60 chemins')
    cli.add_argument('--transfert', type=Path, help='Dossier des exemples produits par controle_transfert.py')
    cli.add_argument('--inspecteur', type=Path, help='Rapport HTML utilisé pour la démonstration')
    args = cli.parse_args()
    if args.images:
        args.images.mkdir(exist_ok=True, parents=True)
    with sync_playwright() as pl:
        browser = pl.chromium.launch(executable_path=shutil.which('chromium'), headless=True)
        check(browser, args)
        browser.close()
