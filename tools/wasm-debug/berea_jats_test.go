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
// transport replaced. Both XML readers see the very same generated article.
func TestBereaWASMLocalJATS(t *testing.T) {
	addr, key := os.Getenv("BEREA_JATS_ADDR"), os.Getenv("BEREA_JATS_KEY")
	if addr == "" && key == "" {
		t.Skip("run plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test")
	}
	host, _, err := net.SplitHostPort(addr)
	if err != nil || host != "127.0.0.1" || key == "" {
		t.Fatal("expected a private loopback service")
	}
	p := loadBerea(t, key)
	if p.configure("http://"+addr, key) != "" {
		t.Fatal("configure failed")
	}
	const endpoint = "https://journals.example.org/render"
	const profile = "jats-inert-v1"
	target := func() map[string]any {
		t.Helper()
		page := p.object("berea_list_providers", map[string]any{"limit": 50})
		for _, item := range page["items"].([]any) {
			provider := item.(map[string]any)
			if provider["id"] != "web" {
				continue
			}
			docs := provider["configuration"].(map[string]any)["structured_documents"].(map[string]any)
			if docs["xml_profiles"].(map[string]any)[profile] != "berea-jats/1" {
				t.Fatal("web provider did not advertise the JATS reader")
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
	for _, rule := range []string{
		`{"url":"https://journals.example.org/","kind":"xml","prefix":true,"xml_profile":"jats-inert-v1"}`,
		`{"url":"https://journals.example.org/report.xml","kind":"xml","query":true,"xml_profile":"jats-inert-v1"}`,
	} {
		refuse("berea_create_web_domain", map[string]any{"hosts": "journals.example.org", "rules": "[" + rule + "]"})
	}
	entry := p.object("berea_create_web_domain", map[string]any{"hosts": "journals.example.org", "rate_limit": 10,
		"rules": `[{"url":"https://journals.example.org/render","kind":"xml","endpoint":true}]`})
	strict := target()
	id, _ := strict["target_id"].(string)
	if id == "" || strict["xml_profile"] != nil || strict["xml_profile_source_id"] != nil {
		t.Fatal("unapproved target advertised a profile")
	}
	request := func(requestID string) map[string]any {
		return map[string]any{"mode": "ingest", "provider_id": "web", "target_id": id, "xml_profile": profile, "request_id": requestID}
	}
	refuse("berea_submit_import", request("no-approval"))
	p.object("berea_update_web_domain", map[string]any{"domain": entry["domain"], "expected_version": fmt.Sprint(entry["version"]),
		"rules": `[{"url":"https://journals.example.org/render","kind":"xml","endpoint":true,"xml_profile":"jats-inert-v1"}]`})
	approved := target()
	source, _ := approved["xml_profile_source_id"].(string)
	if approved["target_id"] != id || approved["xml_profile"] != profile || source == "" || source == id {
		t.Fatal("eligible descriptor did not bind distinct strict and profile identities")
	}
	for field, value := range map[string]any{"mode": "reference", "refresh": true, "include_figures": true, "xml_profile": "unknown"} {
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
	if failed["state"] != "failed" || failed["error"] != "xml_directive" || failed["source_id"] != id || failed["xml_profile"] != nil {
		t.Fatal("omission must retain strict directive refusal")
	}
	job := wait(request("profiled"))
	if job["state"] != "completed" || job["source_id"] != source || job["xml_profile"] != profile || job["job_id"] == failed["job_id"] || job["revision_id"] == nil {
		t.Fatalf("profiled job: state=%v error=%v", job["state"], job["error"])
	}
	out := p.object("berea_inspect_evidence", map[string]any{"revision_id": job["revision_id"]})
	if out["reader_version"] != "berea-jats/1" || out["source_id"] != source || out["revision_id"] != job["revision_id"] || out["title"] != "Synthetic measurements" {
		t.Fatal("wrong profiled evidence")
	}
}
