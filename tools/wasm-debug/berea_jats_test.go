package main

import (
	"encoding/json"
	"fmt"
	"net"
	"os"
	"testing"
	"time"
)

// local-berea.sh starts a disposable real Berea service with only the publisher
// transport replaced. Strict and profiled jobs see the same generated article.
func TestBereaWASMLocalJATS(t *testing.T) {
	addr, key := os.Getenv("BEREA_JATS_ADDR"), os.Getenv("BEREA_JATS_KEY")
	if addr == "" && key == "" {
		t.Skip("run plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test")
	}
	host, _, err := net.SplitHostPort(addr)
	if err != nil || host != "127.0.0.1" || key == "" {
		t.Fatal("expected a private loopback service")
	}
	p := loadBerea(t, key, "never-fetch-private-marker", "xml-stylesheet", "JATS-journalpublishing1-3.dtd")
	if p.configure("http://"+addr, key) != "" {
		t.Fatal("configure failed")
	}
	const endpoint = "https://reports.example.gov/survey/render"
	const strictID = "web:ed77a88c5d17f1b884a2eb05040af2e67ec3cc83d2760b3a726e6e351dfe2b6d"
	profile := os.Getenv("BEREA_JATS_PROFILE")
	modern := os.Getenv("BEREA_JATS_MODERN") == "true"
	reader, other := "berea-jats/1", "jats-inert-v2"
	wantSource := "web:508ba966c628745c851041d5b3dcb36ac6c0d49b0be0116016f7598b089e17de"
	switch profile {
	case "jats-inert-v1":
	case "jats-inert-v2":
		reader, other = "berea-jats/2", "jats-inert-v1"
		wantSource = "web:3927be149759d13e63da28589a07c180970bfcd80c1d4fb1e9916e4d18185aca"
	default:
		t.Fatal("missing test profile")
	}
	target := func() map[string]any {
		t.Helper()
		page := p.object("berea_list_providers", map[string]any{"limit": 50})
		for _, item := range page["items"].([]any) {
			provider := item.(map[string]any)
			if provider["id"] != "web" {
				continue
			}
			docs := provider["configuration"].(map[string]any)["structured_documents"].(map[string]any)
			profiles := docs["xml_profiles"].(map[string]any)
			if profiles["jats-inert-v1"] != "berea-jats/1" || profiles["jats-inert-v2"] != "berea-jats/2" {
				t.Fatal("web provider did not advertise both JATS readers")
			}
			for _, value := range provider["targets"].([]any) {
				v := value.(map[string]any)
				if v["url"] == endpoint && v["kind"] == "xml" {
					return v
				}
			}
		}
		t.Fatal("missing exact XML target")
		return nil
	}
	refuse := func(tool string, args map[string]any) {
		t.Helper()
		out := p.execute(tool, args)
		var failure struct{ Error struct{ Code string } }
		if !out.IsError || json.Unmarshal([]byte(out.Data), &failure) != nil || failure.Error.Code != "invalid_request" {
			t.Fatalf("%s: expected invalid_request, got isError=%t code=%q", tool, out.IsError, failure.Error.Code)
		}
	}
	const rule = `{"url":"` + endpoint + `","kind":"xml","endpoint":true,"xml_profile":%q}`
	for _, rules := range []string{
		fmt.Sprintf(`[{"url":"https://reports.example.gov/","kind":"xml","prefix":true,"xml_profile":%q}]`, profile),
		fmt.Sprintf(`[{"url":"https://reports.example.gov/report.xml","kind":"xml","query":true,"xml_profile":%q}]`, profile),
		fmt.Sprintf("["+rule+","+rule+"]", profile, other),
	} {
		refuse("berea_create_web_domain", map[string]any{"hosts": "reports.example.gov", "rules": rules})
	}
	const plainRules = `[{"url":"` + endpoint + `","kind":"xml","endpoint":true}]`
	entry := p.object("berea_create_web_domain", map[string]any{"hosts": "reports.example.gov", "rate_limit": 10, "rules": plainRules})
	strict := target()
	id, _ := strict["target_id"].(string)
	if id != strictID || strict["xml_profile"] != nil || strict["xml_profile_source_id"] != nil {
		t.Fatal("unapproved target advertised a profile")
	}
	request := func(requestID string) map[string]any {
		return map[string]any{"mode": "ingest", "provider_id": "web", "target_id": id, "xml_profile": profile, "request_id": requestID}
	}
	refuse("berea_submit_import", request("no-approval"))
	update := func(rules string) {
		entry = p.object("berea_update_web_domain", map[string]any{"domain": entry["domain"], "expected_version": fmt.Sprint(entry["version"]), "rules": rules})
	}
	update(fmt.Sprintf("["+rule+"]", profile))
	approved := target()
	source, _ := approved["xml_profile_source_id"].(string)
	if approved["target_id"] != id || approved["xml_profile"] != profile || source != wantSource {
		t.Fatal("eligible descriptor did not bind distinct strict and profile identities")
	}
	mismatched := request("wrong-version")
	mismatched["xml_profile"] = other
	refuse("berea_submit_import", mismatched)
	for field, value := range map[string]any{"mode": "reference", "refresh": true, "include_figures": true, "xml_profile": "unknown", "target_id": source} {
		bad := request("invalid-" + field)
		bad[field] = value
		refuse("berea_submit_import", bad)
	}
	refuse("berea_submit_import", map[string]any{"mode": "ingest", "urls": endpoint, "xml_profile": profile, "request_id": "by-url"})

	wait := func(args map[string]any) map[string]any {
		t.Helper()
		jobs := p.object("berea_submit_import", args)["items"].([]any)
		if len(jobs) != 1 {
			t.Fatal("expected one job")
		}
		jobID, _ := jobs[0].(map[string]any)["job_id"].(string)
		if jobID == "" {
			t.Fatal("missing XML job ID")
		}
		for deadline := time.Now().Add(15 * time.Second); time.Now().Before(deadline); {
			job := p.object("berea_get_job", map[string]any{"job_id": jobID})
			if job["job_id"] != jobID || job["kind"] != "xml" || job["url"] != endpoint || job["include_figures"] == true {
				t.Fatal("unexpected XML job binding")
			}
			if job["state"] != "queued" && job["state"] != "running" {
				return job
			}
			time.Sleep(100 * time.Millisecond)
		}
		t.Fatal("timed out waiting for XML job")
		return nil
	}
	omitted := request("strict")
	delete(omitted, "xml_profile")
	failed := wait(omitted)
	strictError := "xml_directive"
	if modern {
		strictError = "xml_instruction"
	}
	if failed["state"] != "failed" || failed["error"] != strictError || failed["source_id"] != id || failed["xml_profile"] != nil {
		t.Fatalf("unexpected strict XML result: state=%v error=%v", failed["state"], failed["error"])
	}
	refuse("berea_submit_import", request("strict")) // never reuse a request ID across readers
	job := wait(request("profiled"))
	if job["source_id"] != source || job["xml_profile"] != profile || job["job_id"] == failed["job_id"] {
		t.Fatal("profile job was not bound to the advertised identity")
	}
	// Removing the opt-in must neither retarget nor erase a previous job.
	update(plainRules)
	for _, previous := range []map[string]any{failed, job} {
		old := p.object("berea_get_job", map[string]any{"job_id": previous["job_id"]})
		for _, field := range []string{"source_id", "job_id", "xml_profile", "state", "error", "revision_id"} {
			if old[field] != previous[field] {
				t.Fatalf("old job changed %s", field)
			}
		}
	}
	if modern && profile == "jats-inert-v1" {
		if job["state"] != "failed" || job["error"] != "xml_instruction" || job["revision_id"] != nil {
			t.Fatal("v1 must not silently upgrade on a processing instruction")
		}
		return
	}
	if job["state"] != "completed" || job["revision_id"] == nil {
		t.Fatalf("profiled job: state=%v error=%v", job["state"], job["error"])
	}
	out := p.object("berea_inspect_evidence", map[string]any{"revision_id": job["revision_id"]})
	if out["reader_version"] != reader || out["source_id"] != source || out["revision_id"] != job["revision_id"] || out["title"] != "Synthetic measurements" {
		t.Fatal("wrong profiled evidence")
	}
}
