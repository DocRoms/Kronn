#!/usr/bin/env bats

load test_helper

setup() {
    cd "$PROJECT_ROOT/site"
}

@test "each site locale has the full set of pages, alternate URLs and shared media" {
    local lang code suffix home file other
    for lang in fr en es zh; do
        code="$lang"
        suffix=".$lang"
        home="$lang.html"
        if [ "$lang" = fr ]; then
            suffix=""
            home=index.html
        elif [ "$lang" = zh ]; then
            code=zh-Hans
        fi
        for file in "$home" {agents,automatiser,suivi,connexions,reprise,installer,fonctions}"$suffix.html" \
                    "media/brief$suffix.html" "media/col/$home"; do
            grep -Fq "<html lang=\"$code\">" "$file"
            for other in fr en es zh-Hans; do
                grep -Fq "hreflang=\"$other\"" "$file"
            done
            grep -Fq 'i18n.js"' "$file"
        done
        grep -Fq 'src="galerie.js"' "$home"
        grep -Fq 'src="films.js"' "$home"
        if [ "$lang" != fr ]; then
            grep -Fq "src=\"locales/$lang.js\"" "$home"
            [ -s "locales/$lang.js" ]
        fi
    done
}

@test "public galleries reference real application screenshots" {
    local file
    local -a assets
    mapfile -t assets < <(grep -Eo "photo\\('[^']+'" galerie.js | cut -d"'" -f2)
    [ "${#assets[@]}" -ge 8 ]
    for file in "${assets[@]}"; do
        [ -s "screenshots/$file" ]
    done
    mapfile -t assets < <(grep -Eo "capture\\('[^']+'" galerie.js | cut -d"'" -f2)
    [ "${#assets[@]}" -gt 0 ]
    for file in "${assets[@]}"; do
        [ -s "media/$file.png" ]
    done
}

@test "each demo includes its poster and both video formats" {
    local stem poster
    local -a videos posters
    mapfile -t videos < <(sed -nE "s|.*file:(library\\+)?'([^']+)'.*|\\1\\2|p" films.js | sed 's|^library+|screenshots/kronn-|')
    mapfile -t posters < <(sed -nE "s/.*poster:'([^']+)'.*/\\1/p" films.js)
    [ "${#videos[@]}" -gt 0 ]
    [ "${#videos[@]}" -eq "${#posters[@]}" ]
    for stem in "${videos[@]}"; do
        [ -s "$stem.mp4" ]
        [ -s "$stem.webm" ]
    done
    for poster in "${posters[@]}"; do
        [ -s "media/$poster" ]
    done
}

@test "every homepage explains deterministic automation without a fixed plugin count" {
    grep -Fq 'automatisations déterministes' index.html
    grep -Fq 'Deterministic automation' en.html
    grep -Fq 'Automatización determinista' es.html
    grep -Fq '确定性自动化' zh.html
    run grep -E '20 (plugins )?(configurés|configured|configurados)|20 个插件' index.html en.html es.html zh.html
    [ "$status" -eq 1 ]
}
