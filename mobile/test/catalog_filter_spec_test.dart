// The app's store filters must match web/catalog-filters.json, which the
// website uses too: same options, and the same results on its shared cases.
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/catalog.dart';
import 'package:gamenight/catalog_filter_spec.dart';
import 'package:gamenight/screens/catalog_filters.dart';

void main() {
  final spec =
      jsonDecode(File('../web/catalog-filters.json').readAsStringSync())
          as Map<String, dynamic>;
  Map<String, String> options(String key) => {
        for (final o in spec[key] as List)
          o['id'] as String: o['label'] as String
      };

  test('options match the shared definition', () {
    expect(playerCounts, spec['players']);
    expect(priceOptions, options('price'));
    expect(platformOptions, options('platforms'));
    expect(personalLabels, options('personal'));
    expect(roomFilterLabel, spec['room']['label']);
    expect(tagMatch, spec['tag_match']);
    expect(tagAliases, spec['tag_aliases']);
    expect(browserLibraryPath, spec['browser_library']);
    expect([
      for (final s in CatalogSort.values)
        {
          'id': s.id,
          'label': s.label,
          'short': s.short,
          if (s.personal) 'personal': true
        }
    ], spec['sorts']);
  });

  final cases = spec['cases'] as Map<String, dynamic>;
  final games = parseCatalog(cases['games'] as List);
  List<String> ids(Iterable<CatalogGame> list) => [for (final g in list) g.id];

  test('shared filter cases', () {
    for (final c in cases['filters'] as List) {
      final f = c['filter'] as Map;
      final filter = CatalogFilter(
          query: f['q'] as String? ?? '',
          tags: {...(f['tags'] as List? ?? const []).cast<String>()},
          players: f['players'] as int?,
          price: f['price'] as String?,
          platform: f['platform'] as String?,
          browserGames: browserGameIds(cases['browser_library']));
      expect(ids(games.where(filter.matches)), c['expect'], reason: '$f');
    }
  });

  test('shared sort cases', () {
    for (final c in cases['sorts'] as List) {
      final sort = CatalogSort.values.firstWhere((s) => s.id == c['sort']);
      expect(ids(sortCatalog(games, sort)), c['expect'], reason: c['sort']);
    }
  });

  availabilityTests();

  test('shared tag cases', () {
    for (final c in cases['tags'] as List) {
      expect(normalizeTags((c['tags'] as List).cast<String>()), c['expect']);
    }
  });
}

void availabilityTests() {
  final spec =
      jsonDecode(File('../web/catalog-filters.json').readAsStringSync())
          as Map<String, dynamic>;
  final a = spec['availability'] as Map<String, dynamic>;
  final cases = spec['cases'] as Map<String, dynamic>;
  final games = parseCatalog(cases['games'] as List);
  final browser = browserGameIds(cases['browser_library']);

  test('availability matches the shared definition', () {
    expect(cardOfferLabels, a['labels']);
    expect(cardOfferReasons, a['reasons']);
    expect(cardOfferRank, a['rank']);
    expect(cardOfferDim, a['dim']);
    expect(cardOfferIds.values.toSet(), (a['rank'] as Map).keys.toSet());
  });

  test('shared availability cases', () {
    for (final c in cases['availability'] as List) {
      final d = c['device'] as Map;
      final device = CardDevice(
          os: d['os'] as String,
          hostsHere: d['hosts_here'] as bool,
          desktopApp: d['desktop_app'] as bool);
      CardAvailability of(CatalogGame g) =>
          cardAvailability(g.platforms, browser.contains(g.id), device);
      for (final g in games) {
        final got = of(g);
        expect(
            [cardOfferIds[got.offer], if (got.text.isNotEmpty) got.text]
                .join(' '),
            (c['expect'] as Map)[g.id],
            reason: '$d ${g.id}');
      }
      final featured =
          byRank(sortCatalog(games, CatalogSort.store), (g) => of(g).rank);
      expect([for (final g in featured) g.id], c['featured'], reason: '$d');
    }
  });
}
