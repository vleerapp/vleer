import SwiftUI
import VleerKit

struct MediaCard: View {
    let imageId: String?
    let title: String
    var subtitle: String?
    var width: CGFloat?
    var circular = false
    var badges: SourceBadges?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            CoverView(imageId: imageId, size: width, circular: circular)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
                if let badges {
                    SourceBadgeRow(sources: badges)
                }
            }
            .frame(maxWidth: width ?? .infinity, alignment: .leading)
        }
    }
}

struct CatalogCard: View {
    @Environment(Engine.self) private var engine
    let item: CatalogItem
    let width: CGFloat?
    var badged = true
    @State private var owned: SongInfo?

    private var menuTarget: MenuTarget? {
        guard item.kind == .song else { return nil }
        if let owned { return .song(owned) }
        return .missing(item)
    }

    private var subtitle: String {
        guard item.kind == .album else { return item.credit }
        return [item.year, item.credit].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        let tile = MediaCard(
            imageId: item.artwork,
            title: item.title,
            subtitle: subtitle,
            width: width,
            circular: item.kind == .artist,
            badges: badged ? engine.catalogBadges : nil
        )
        if item.kind == .song || item.isStation {
            Button {
                engine.playCatalog(item)
            } label: {
                tile
            }
            .buttonStyle(.plain)
            .menu(menuTarget)
            .task(id: engine.libraryVersion) {
                owned = (try? engine.core.catalogRows(found: [item]))?.first?.song
            }
        } else {
            NavigationLink(value: item) {
                tile
            }
            .buttonStyle(.plain)
        }
    }
}

struct CatalogCardShelf: View {
    let title: String
    let items: [CatalogItem]
    var badges: SourceBadges?

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.gap) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Theme.gapSmall) {
                    SectionTitle(title: title)
                    if let badges { SourceBadgeRow(sources: badges) }
                }
                VStack(alignment: .leading, spacing: Theme.gapSmall) {
                    SectionTitle(title: title)
                    if let badges { SourceBadgeRow(sources: badges) }
                }
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Theme.gap) {
                    ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                        CatalogCard(item: item, width: 130, badged: false)
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
            .padding(.horizontal, -Theme.margin)
        }
    }
}
