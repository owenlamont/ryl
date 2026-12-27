package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"
	"time"

	v2 "go.yaml.in/yaml/v2"
	v3 "go.yaml.in/yaml/v3"
	v4 "go.yaml.in/yaml/v4"
)

type decoder interface{ Decode(any) error }

func typed(value any) any {
	switch value := value.(type) {
	case []any:
		for i := range value {
			value[i] = typed(value[i])
		}
	case map[string]any:
		for key := range value {
			value[key] = typed(value[key])
		}
	case map[any]any:
		mapping := map[string]any{}
		for key := range value {
			mapping[fmt.Sprint(key)] = typed(value[key])
		}
		return mapping
	case float64:
		return fmt.Sprintf("!float %v", value)
	case time.Time:
		return value.Format("!date 2006-01-02")
	}
	return value
}

func documents(d decoder) []any {
	docs := []any{}
	for {
		var doc any
		if err := d.Decode(&doc); errors.Is(err, io.EOF) {
			return docs
		} else if err != nil {
			return nil
		}
		docs = append(docs, typed(doc))
	}
}

func main() {
	var cases []string
	if err := json.NewDecoder(os.Stdin).Decode(&cases); err != nil {
		panic(err)
	}
	results := []map[string]any{}
	for _, yaml := range cases {
		results = append(results, map[string]any{
			"go-yaml v2": documents(v2.NewDecoder(strings.NewReader(yaml))),
			"go-yaml v3": documents(v3.NewDecoder(strings.NewReader(yaml))),
			"go-yaml v4": documents(v4.NewDecoder(strings.NewReader(yaml))),
		})
	}
	if err := json.NewEncoder(os.Stdout).Encode(results); err != nil {
		panic(err)
	}
}
