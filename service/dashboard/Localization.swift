import Foundation

// macOS chooses the bundle localization, including the per-app override.
// Only fixed UI strings are keys. Values are never used as format strings.
func L(_ key: String, _ values: CustomStringConvertible...) -> String {
    let text = Bundle.main.localizedString(forKey: key, value: key, table: nil)
    guard !values.isEmpty else { return text }
    return DashboardText.fill(text, values.map(\.description))
}

enum DashboardText {
    // A single pass lets translators change word order without interpreting a
    // percent sign or another placeholder inside an inserted value.
    static func fill(_ template: String, _ values: [String]) -> String {
        let parts = template.split(separator: "{", omittingEmptySubsequences: false)
        guard let first = parts.first else { return template }
        var result = String(first)
        for part in parts.dropFirst() {
            guard let end = part.firstIndex(of: "}"), let index = Int(part[..<end]),
                  values.indices.contains(index) else {
                result += "{" + part
                continue
            }
            result += values[index]
            result += part[part.index(after: end)...]
        }
        return result
    }
}
