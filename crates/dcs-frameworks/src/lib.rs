//! Lua scripting frameworks for DCS missions: download from GitHub and add to
//! a mission repository.
//!
//! Each framework's files go to `scripts/` (committed, so the version stays
//! the same until you update it) and get their own mission-start trigger rule,
//! `dcsm: <name> <version>`, ahead of all other rules: in DCS the frameworks
//! are loaded before any of the mission's own scripts. Frameworks that need
//! MIST get it too, unless the mission already loads a MIST.

use std::io::Read;

use dcs_repo::RepoFiles;
use dcs_repo::scripts;

/// A framework in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Framework {
    /// Name of its trigger rule (`dcsm: <key> <version>`) and of the command.
    pub key: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub homepage: &'static str,
    /// Needs MIST loaded first.
    pub needs_mist: bool,
}

/// All frameworks, in load order.
pub const ALL: [Framework; 5] = [
    Framework {
        key: "MIST",
        title: "MIST",
        summary: "Mission Scripting Tools: utility functions and databases",
        homepage: "https://github.com/mrSkortch/MissionScriptingTools",
        needs_mist: false,
    },
    Framework {
        key: "MOOSE",
        title: "MOOSE",
        summary: "Mission Object Oriented Scripting Environment",
        homepage: "https://github.com/FlightControl-Master/MOOSE",
        needs_mist: false,
    },
    Framework {
        key: "CTLD",
        title: "CTLD",
        summary: "Combat Troop and Logistics Drop (brings its own MIST)",
        homepage: "https://github.com/ciribob/DCS-CTLD",
        needs_mist: true,
    },
    Framework {
        key: "CSAR",
        title: "CSAR",
        summary: "Combat Search and Rescue (brings its own MIST)",
        homepage: "https://github.com/ciribob/DCS-CSAR",
        needs_mist: true,
    },
    Framework {
        key: "Skynet",
        title: "Skynet IADS",
        summary: "Integrated air defence for SAM sites and EWRs (needs MIST)",
        homepage: "https://github.com/walder/Skynet-IADS",
        needs_mist: true,
    },
];

/// The framework with this key (case ignored).
pub fn find(key: &str) -> Option<&'static Framework> {
    ALL.iter().find(|f| f.key.eq_ignore_ascii_case(key))
}

/// Load order of a framework key; unknown keys after all frameworks.
pub fn rank(key: &str) -> usize {
    ALL.iter().position(|f| f.key == key).unwrap_or(ALL.len())
}

/// A downloaded framework.
#[derive(Debug, Clone)]
pub struct Download {
    /// `MOOSE 2.9.19`.
    pub label: String,
    /// Files in load order.
    pub files: Vec<(String, Vec<u8>)>,
    /// The MIST it brings or needs, used if the mission has none.
    pub mist: Option<Box<Download>>,
}

/// Downloads the current release of a framework.
pub fn download(framework: &Framework) -> Result<Download, String> {
    let gh = GitHub::new();
    let raw = |repo: &str, rev: &str, path: &str| {
        gh.bytes(&format!(
            "https://raw.githubusercontent.com/{repo}/{rev}/{path}"
        ))
    };
    Ok(match framework.key {
        "MIST" => {
            let repo = "mrSkortch/MissionScriptingTools";
            let tag = gh.latest_tag(repo)?;
            Download {
                label: format!("MIST {tag}"),
                files: vec![("mist.lua".into(), raw(repo, &tag, "mist.lua")?)],
                mist: None,
            }
        }
        "MOOSE" => {
            let repo = "FlightControl-Master/MOOSE";
            let release = gh.latest(repo)?;
            Download {
                label: format!("MOOSE {}", release.tag),
                files: vec![(
                    "Moose_.lua".into(),
                    gh.bytes(&release.asset("Moose_.lua")?)?,
                )],
                mist: None,
            }
        }
        "CTLD" => {
            let repo = "ciribob/DCS-CTLD";
            let release = gh.latest(repo)?;
            let tag = release.tag.clone();
            Download {
                label: format!("CTLD {tag}"),
                files: vec![
                    (
                        "CTLD-i18n.lua".into(),
                        gh.bytes(&release.asset("CTLD-i18n.lua")?)?,
                    ),
                    ("CTLD.lua".into(), gh.bytes(&release.asset("CTLD.lua")?)?),
                ],
                mist: Some(Box::new(Download {
                    label: format!("MIST (from CTLD {tag})"),
                    files: vec![("mist.lua".into(), raw(repo, &tag, "mist.lua")?)],
                    mist: None,
                })),
            }
        }
        "CSAR" => {
            // No releases since 2016; the current version is on master.
            let repo = "ciribob/DCS-CSAR";
            let (sha, date) = gh.head(repo, "master")?;
            Download {
                label: format!("CSAR {date} ({})", &sha[..7.min(sha.len())]),
                files: vec![("CSAR.lua".into(), raw(repo, &sha, "CSAR.lua")?)],
                mist: Some(Box::new(Download {
                    label: format!("MIST (from CSAR {date})"),
                    files: vec![("mist.lua".into(), raw(repo, &sha, "mist.lua")?)],
                    mist: None,
                })),
            }
        }
        "Skynet" => {
            let repo = "walder/Skynet-IADS";
            let tag = gh.latest_tag(repo)?;
            Download {
                label: format!("Skynet {tag}"),
                files: vec![(
                    "skynet-iads-compiled.lua".into(),
                    raw(repo, &tag, "demo-missions/skynet-iads-compiled.lua")?,
                )],
                mist: Some(Box::new(download(&ALL[0])?)),
            }
        }
        other => return Err(format!("no download for {other}")),
    })
}

/// Adds a downloaded framework to the repository, or updates it. Adds its
/// MIST first if it needs one and the mission loads none. Returns what was
/// added, for messages.
pub fn install(repo: &mut RepoFiles, download: &Download) -> dcs_repo::Result<Vec<String>> {
    let mut added = Vec::new();
    if let Some(mist) = &download.mist
        && !scripts::has_mist(repo)?
    {
        scripts::set_managed(repo, &mist.label, &mist.files, rank)?;
        added.push(mist.label.clone());
    }
    scripts::set_managed(repo, &download.label, &download.files, rank)?;
    added.push(download.label.clone());
    Ok(added)
}

/// Removes a framework: its rule and its files. Returns the removed files.
pub fn remove(repo: &mut RepoFiles, framework: &Framework) -> dcs_repo::Result<Vec<String>> {
    scripts::remove_managed(repo, framework.key)
}

/// The installed frameworks: key and rule label (`MOOSE 2.9.19`).
pub fn installed(repo: &RepoFiles) -> dcs_repo::Result<Vec<(String, String)>> {
    Ok(scripts::list(repo)?
        .rules
        .iter()
        .filter_map(|r| {
            let key = r.managed()?;
            let label = r.comment.strip_prefix(scripts::MANAGED_PREFIX)?;
            Some((key.to_owned(), label.to_owned()))
        })
        .collect())
}

struct Release {
    tag: String,
    assets: Vec<(String, String)>,
}

impl Release {
    fn asset(&self, name: &str) -> Result<String, String> {
        self.assets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, url)| url.clone())
            .ok_or_else(|| format!("release {} has no {name}", self.tag))
    }
}

struct GitHub {
    agent: ureq::Agent,
}

impl GitHub {
    fn new() -> GitHub {
        let agent = ureq::Agent::config_builder()
            .user_agent("dcsm")
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .into();
        GitHub { agent }
    }

    fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self
            .agent
            .get(url)
            .call()
            .map_err(|e| format!("downloading {url}: {e}"))?;
        let mut out = Vec::new();
        response
            .into_body()
            .into_with_config()
            .limit(64 * 1024 * 1024)
            .reader()
            .read_to_end(&mut out)
            .map_err(|e| format!("downloading {url}: {e}"))?;
        Ok(out)
    }

    fn json(&self, url: &str) -> Result<serde_json::Value, String> {
        serde_json::from_slice(&self.bytes(url)?).map_err(|e| format!("{url}: {e}"))
    }

    fn latest(&self, repo: &str) -> Result<Release, String> {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let j = self.json(&url)?;
        let tag = j["tag_name"]
            .as_str()
            .ok_or_else(|| format!("{url}: no tag_name"))?
            .to_owned();
        let assets = j["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some((
                    a["name"].as_str()?.to_owned(),
                    a["browser_download_url"].as_str()?.to_owned(),
                ))
            })
            .collect();
        Ok(Release { tag, assets })
    }

    fn latest_tag(&self, repo: &str) -> Result<String, String> {
        Ok(self.latest(repo)?.tag)
    }

    /// Commit and date (`YYYY-MM-DD`) of a branch's head.
    fn head(&self, repo: &str, branch: &str) -> Result<(String, String), String> {
        let url = format!("https://api.github.com/repos/{repo}/commits/{branch}");
        let j = self.json(&url)?;
        let sha = j["sha"].as_str().ok_or_else(|| format!("{url}: no sha"))?;
        let date = j["commit"]["committer"]["date"].as_str().unwrap_or("");
        Ok((sha.to_owned(), date.chars().take(10).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog() {
        assert_eq!(find("moose").unwrap().key, "MOOSE");
        assert!(rank("MIST") < rank("CTLD") && rank("MIST") < rank("Skynet"));
        assert_eq!(rank("mine"), ALL.len());
    }

    /// Downloads from GitHub: `cargo test -p dcs-frameworks -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_all() {
        for f in &ALL {
            let d = download(f).unwrap();
            println!(
                "{} {:?}",
                d.label,
                d.files
                    .iter()
                    .map(|(n, b)| (n, b.len()))
                    .collect::<Vec<_>>()
            );
            assert!(d.files.iter().all(|(_, b)| b.len() > 10_000));
        }
    }
}
