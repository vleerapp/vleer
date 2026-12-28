import SwiftUI
import VleerKit

struct DetailHeader: View {
    let imageId: String?
    let title: String
    var artist: String?
    var artistNames: [String] = []
    var subtitle: String?
    var circular = false
    var badges: SourceBadges?

    var body: some View {
        VStack(spacing: 16) {
            CoverView(imageId: imageId, size: 240, circular: circular)
            VStack(spacing: 4) {
                Text(title)
                    .font(Theme.sectionTitle)
                    .foregroundStyle(Theme.text)
                    .multilineTextAlignment(.center)
                    .balanced()
                if let artist, !artist.isEmpty {
                    if artistNames.isEmpty {
                        artistText(artist)
                    } else {
                        ArtistLink(names: artistNames) { artistText(artist) }
                    }
                }
                if let subtitle, !subtitle.isEmpty {
                    subtitleText(subtitle)
                        .balanced()
                }
                if let badges {
                    SourceBadgeRow(sources: badges, large: true)
                }
            }
        }
        .frame(maxWidth: .infinity)
    }
}

extension DetailHeader {
    func subtitleText(_ value: String) -> some View {
        Text(value)
            .font(Theme.subtext)
            .foregroundStyle(Theme.textSecondary)
            .multilineTextAlignment(.center)
    }

    func artistText(_ value: String) -> some View {
        Text(value)
            .font(Theme.sectionCredit)
            .foregroundStyle(Theme.text)
            .multilineTextAlignment(.center)
            .balanced()
    }
}

struct ArtistLink<Label: View>: View {
    @Environment(Engine.self) private var engine
    let names: [String]
    @ViewBuilder let label: () -> Label

    var body: some View {
        if names.count == 1, let name = names.first {
            Button {
                open(name)
            } label: {
                label()
            }
            .buttonStyle(.plain)
        } else {
            Menu {
                ForEach(names, id: \.self) { name in
                    Button {
                        open(name)
                    } label: {
                        MenuLabel(name, "artist")
                    }
                }
            } label: {
                label()
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
        }
    }

    private func open(_ name: String) {
        engine.openArtist(name)
    }
}
